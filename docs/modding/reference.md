# Resource script reference

Writing a new script? Start with the [eight recipes](recipes.md). For an existing Lua resource see [porting](fivem.md) and [compatibility functions](#compatibility-functions). This describes SixM's additions to sandboxed Luau, not the language library or the [native mod API](native-mods.md).

Each resource has a separate VM per side. Client: 64 MiB and 100 ms per guarded call. Server: 256 MiB and 500 ms. Nested work shares the deadline. No general filesystem, process or web API. Use short handlers, not blocking loops. A result of **void** means no return values; `?` marks optional arguments. Examples are fragments: `id` is a current player number, `fn` a function, `obj` an object number. Never trust client arguments; use the sender ID supplied by the server.

## Manifest

Make a folder with 1–48 ASCII letters, digits, hyphens or underscores. Its `resource.toml` takes only the keys below. Use relative paths inside that folder, no parent steps. Lists default to empty; scripts load in list order. Only package public data: every joining client can receive it. Client bundles are cached by hash. The [bundle size](../../crates/larp-net/src/proto.rs) counts file paths and stored contents, including encoded assets and metadata: 6 MiB maximum, not 6 MiB per file.

| Key | Type and effect | Example |
|---|---|---|
| `description` | String shown by the server; default empty. | `description = "Counter"` |
| `version` | Display string; default empty. | `version = "1.0"` |
| `server_scripts` | Server-only UTF-8 script paths. | `server_scripts = ["server.luau"]` |
| `client_scripts` | UTF-8 scripts delivered to clients. | `client_scripts = ["client.luau"]` |
| `files` | Extra client text paths without a page; with a page these become browser assets instead. Files alone do not start a client VM. | `files = ["ui/main.css"]` |
| `ui_page` | Optional local HTML entry, packed automatically. See [NUI](../../NUI.md). | `ui_page = "ui/index.html"` |
| `autostart` | Boolean, true by default. If false, use the server console to start. | `autostart = false` |
| `voice` | Required table only for the folder named `voice`, which also needs a client script. All three distances required, nondecreasing, 1–120 metres. | `[voice]` |
| `voice.whisper_m` | First distance, under that table. | `whisper_m = 3.0` |
| `voice.normal_m` | Middle distance. | `normal_m = 12.0` |
| `voice.shout_m` | Last distance. | `shout_m = 30.0` |

Use at most 512 distinct browser assets including the entry. Paths up to 240 bytes, slash-separated ASCII letters, digits, dots, underscores or hyphens, no leading/trailing dots per segment, no device names or case collisions. Check [allowed extensions and message validation](../../crates/sixm-script/src/nui.rs). Reserve `.sixm-nui-v1` and `.sixm-fivem-v1` for the loader.

## Shared

| Global | Meaning | Example |
|---|---|---|
| `resource` | Folder name string. | `print(resource)` |
| `SERVER` | True on server, otherwise unset. | `if SERVER then print("host") end` |
| `CLIENT` | True on client, otherwise unset. | `if CLIENT then print("game") end` |

| Function | Arguments | Result and limits | Example |
|---|---|---|---|
| `print` | `...` | Void. Logs one line prefixed with the resource name. | `print("ready", resource)` |
| `now` | none | Seconds since this VM started, not wall time. | `now()` |
| `on` | `name, fn` | Void. Adds local handler `fn(...)`, not a network listener. | `on("ready", print)` |
| `emit` | `name, ...` | Void. Client calls this VM's listeners immediately; server queues JSON arguments for all resources, including itself. | `emit("ready", 1)` |
| `net.on` | `name, fn` | Void. Server callback `fn(sender, ...)`, client `fn(...)`. Only registered events dispatch. | `net.on("demo:count", print)` |
| `register_command` | `name, fn, options?` | Void. One word, leading slashes removed, lowercased. Replaces same VM registration. Options `help` (empty), `restricted` (false; enforced server-side only), `usage` (how it is typed, up to 120 characters) and `details` (a list of up to 12 lines, one for each value), both for the chat's `/help <command>`, and `complete`: the words Tab offers for each value, a list of lists (`{{"rain", "sunny"}, {"now"}}`), or one list for the first value; single words only, up to 8 values of 128 words. | `register_command("count", fn, {help="Show count", usage="/count [n]", details={"n: how many"}, complete={{"all"}}})` |
| `set_timeout` | `ms, fn` | Timer ID. Calls `fn()` once on a due timer pass. Negative delays become zero. | `set_timeout(500, fn)` |
| `set_interval` | `ms, fn` | Timer ID. Repeats `fn()` at most once per pass; repeat minimum 1 ms. | `set_interval(1000, fn)` |
| `clear_timer` | `timerId` | Void. A call already collected for this pass may still run. | `clear_timer(timerId)` |
| `json.encode` | `value` | JSON string; unsupported values can raise errors. | `json.encode({count=2})` |
| `json.decode` | `text` | Luau value; null becomes nil. Invalid JSON raises an error in native resources. | `json.decode("[1,2]")` |

Commands call `fn(source, args, raw)`. Console source is 0; client uses its own ID or 0 if absent. `args` is a one-based list of whitespace-separated strings after the command; `raw` includes the command without slash, trimmed. First matching resource wins. A normal network message including its event name and envelope must fit the 1 MiB body limit. Send small JSON values: strings, finite numbers, booleans, lists or string-keyed tables. Null holes can disappear. Client events and commands share a default burst of 60, replenishing one every 50 ms; excess is dropped. Prefix custom events with your resource name.

## Server

Moderation also uses `moderate` for goto, bring and acceptbring (code in reason)
from a live player command, and for admin moves: `tp` (the destination's id in
reason, `"<id> force"` to move an admin too) and `tp_group` (`"force"` in
reason for the same). Reserve `moderation:move` for server replies.

A move is only a request: the moved player's own game makes it, or refuses.
The server tells the admin how each ended, from where it sees the player:
`Moved #20 to #30.` once they are near the spot (40 m; 80 m from a group's
centre), `#20 is already at #30.` if they were that near when asked (being
seen there proves nothing), `#20 didn't arrive.` after 20 seconds,
`#20 left before arriving.`,
or `#20 couldn't move: <reason>.` when their game says no with
`moderation:refused`. A group is told once, as `Moved 18 of 20; 2 didn't
arrive.` An older game says nothing when it refuses, so the server falls back
to the position check and the 20 seconds. Reserve `moderation:refused` for the
game's own refusals: a game sends it with one string (its reason, shown to the
admin as one short line), and only the player asked can settle their own move:
the newest one, when they wait on a group's and a single one. Each game's
first two refusals in a second count; the rest are dropped.

A server player has `id`, `name`, `key`, `zone` and, when known, `pos={x,y,z}` and `car`: `{object, driver}` for the shared car their game says they are in (`driver` true while they drive it), or false for none. `car` is nil on older servers and in `player_joined`/`player_left`. Keep the key private. IDs and zone numbers are unsigned 32-bit integers. Use the server's own checks for permissions and zone policy, not client UI.

| Function | Arguments | Result and limits | Example |
|---|---|---|---|
| `players` | none | List of server player records, not just one zone. | `players()` |
| `player` | `id` | Player record or nil. | `player(id)` |
| `net.emit` | `target, name, ...` | Void. One player, or all for negative targets (use -1). No delivery receipt. | `net.emit(id, "demo:count", 2)` |
| `notice` | `id, text` | Void. Server notice to one player. | `notice(id, "Saved")` |
| `moderate` | `src, action, id, reason, ticket?` | Only in moderation. Session-checked kick, list, confirm, ban, bans, unban or whitelist (id 0, arguments in reason). From the server window (src 0), ban with id 0 and ticket `fluxer:<id>` bans that Fluxer account. Returns reply text. | `moderate(src, "kick", id, "Session ended")` |
| `step_move_group` | `enabled` | Only in moderation. Advances a queued group move if it is time and the admin and destination are still eligible. Also settles every move asked of a game (arrived, refused, gone or late) and tells the admin. Returns whether anything is still to process. | `step_move_group(moves == "admin")` |
| `move_refused` | `src, reason` | Only in moderation. A game's refusal of the move it was asked for (`reason` is its own text, shown plainly and shortened). Settles that player's pending move and tells the admin; does nothing when none is pending for `src`. | `move_refused(src, reason)` |
| `kick` | `id, reason?` | Boolean success. Default reason `kicked`. | `kick(id, "Session ended")` |
| `is_admin` | `id` | Boolean: console or current player's key in the admin set. | `is_admin(id)` |
| `chat.admin_tag` | none | Only in chat. `[admin_tag]` from server.toml: `{enabled, text, color={r,g,b}, brackets, bold, colours, length}`, with `colours` the names a tag's colour may be given by and `length` the longest word. | `chat.admin_tag().text` |
| `commands` | none | List of resource command records `{name, help, restricted, resource, usage, details, complete}`. | `commands()` |
| `execute` | `line` | Void. Queues a resource console line as source 0. Never forward untrusted text. | `execute("resources")` |
| `store.get` | `key` | Stored JSON value or nil. String key local to this resource. | `store.get("count")` |
| `store.set` | `key, value` | Void. Rewrites `store.json`; nil removes. Serialized map over 4 MiB or write error raises; memory may already have changed. | `store.set("count", 2)` |
| `give_weapon` | `id, name` | Void. Queue a server-only request for the optional weapons resource. Same recipient permissions, rate and matching as /weapon. No delivery receipt. | `give_weapon(id, "pistol")` |
| `spawn_car` | `id, model` | Shared object ID or nil. Hex string up to 64 bits without prefix. Needs player position; requests a car 5 m ahead. Server cap 16 non-ambient objects per owner. | `spawn_car(id, "3d45e1e69ec09232")` |
| `spawn_car` (opt in) | `id, model, {handoff=true, at?, heading?}` | Same return. `at={x,y,z}` with `heading` in degrees places it there instead, within 150 m of the player (nil if farther; 30 m on servers before 2026-12-14). Replaces this resource's empty cars for the holder only on success. Leave, reconnect or zone change transfers to a connected exact rider in the old zone (accepted state <=2 s, driver then seat then ID); otherwise deletes. Seat reports are not independent proof. Stop/reload clears even inherited cars. Do not also delete on leave. | |
| `remove_held_car` | `id` | Boolean. Deletes one opt-in car held in this resource instance, seated car first then newest ID, even if occupied. No effect on ordinary spawns. | |
| `remove_object` | `obj` | Boolean success; takes an object ID, not a model. | `remove_object(obj)` |
| `set_zone` | `id, zone` | Boolean success, including unchanged; false for absent or unannounced player. Not the chat command's range check. | `set_zone(id, 0)` |
| `set_zone_ambient` | `zone, on` | Void. Whether the games in a zone share their own people, traffic and parked cars with each other (on until told otherwise, for every zone). Off: what was shared there is removed, new shares of that kind are refused, and no one there runs a shared population; players' and scripts' cars are shared as anywhere. Kept until turned on again or the server stops. Absent on servers before 2026-12-14: check `if set_zone_ambient then`. | `set_zone_ambient(zone, false)` |
| `world.get` | none | `{hour, minute, minute_ms, weather, cycle}`. `weather` is a name, `none`, or a `0x` hash set in the server window. `cycle`: it changes by itself. | `world.get().weather` |
| `world.set_time` | `"HH:MM"` | `true`, or `false` and why. For every player on the server, in every zone. Each change is sent to everyone, so change it when something happens, not every tick. | `world.set_time("21:30")` |
| `world.set_minute_ms` | `ms` | `true`, or `false` and why. Real milliseconds a game minute: a whole number from 100 to 3600000, 0 stops the clock. | `world.set_minute_ms(0)` |
| `world.set_traffic` | `number` | How much traffic free roam has, from 0 (no new cars) to 1 (the game's normal amount). Returns true, or false and why. `world.get()` has it as `traffic`. | `world.set_traffic(0.5)` |
| `world.set_people` | `number` | The same for people on foot. `world.get()` has it as `people`. | `world.set_people(0.8)` |
| `world.set_weather` | `name, instant?` | `true` (and `"queued"` while another change runs), or `false` and why. `sunny`, `clear`, `clouds`, `overcast`, `fog`, `drizzle`, `rain`, `thunder`, `hurricane`, `none` (each player's own) or `cycle`. Normally blends for 30 seconds. | `world.set_weather("thunder", true)` |
| `voice.set_mode` | `id, mode` | Only `voice`. Returns metres or nil for missing player, policy or mode. Byte 0 whisper, 1 normal, 2 shout. | `voice.set_mode(id, 1)` |
| `voice.join` | `id, channel` | Only `voice`. Puts the player on voice channel `channel`, a whole number from 0. Returns true, also if they already were on it; false for a missing player, no voice policy, or 8 channels already. Players on a channel hear one another's talking in the same zone however far apart, within the usual limit of 8 talkers heard at once. See the [voice resource](../../apps/sixm-server/resources/voice/README.md). | `voice.join(id, 3)` |
| `voice.leave` | `id, channel` | Only `voice`. Takes the player off the channel. Returns true if they were on it. Stopping or restarting `voice` and a player leaving do this for you. | `voice.leave(id, 3)` |

## Client

| Function | Arguments | Result and limits | Example |
|---|---|---|---|
| `me` | none | Local `{id,name}` or nil. | `me()` |
| `players` | none | List of `{id,name}` only: self when available plus players in view. | `players()` |
| `player` | `id` | Record or nil. Adds `pos={x,y,z}` when known; your own also `heading`, 0–360 degrees as `GetEntityHeading` gives it. | `player(id)` |
| `roster_session` | none | Table: `mode` (story/free at VM setup), optional `latency` (round trip ms, capped at 99999). | `roster_session()` |
| `net.emit` | `name, ...` | Void. Queues an event to server listeners; sender supplied automatically. | `net.emit("demo:count", 2)` |
| `execute` | `line` | Void. Queues `settings` or `rebinds` locally, and `tp` too unless a running resource registers its own `tp` (which then gets every `/tp`, the F9 console's too); other names try client commands before the server. Not a general F9 console. | `execute("settings")` |
| `commands` | none | The running resources' own commands in this game, `{name, help, usage, details, complete, resource}`, restricted ones left out. | `commands()` |
| `files.read` | `path` | Exact bundle text key to string or nil; not decoded browser assets. | `files.read("data.json")` |
| `weapon_step` | `key?` | Weapons resource only. Verified server selection or nil to poll. Returns waiting or a final status. | `weapon_step(nil)` |
| `skin.set` | `hex` | Void. Request a ped by 64-bit hex string; optional `0x`. Invalid hex raises. | `skin.set(pedHex)` |
| `skin.reset` | none | Void. Request return to original appearance. | `skin.reset()` |
| `skin.current` | none | 16-digit hex model string or nil. | `skin.current()` |
| `anim.play` | `dict, clip, opts?` | True. Plays a clip on your own ped by dictionary and clip name (printable, 1 to 200 characters), loaded first and started within 5 s or dropped. `opts.mode`: `"loop"` (default) runs until stopped or for `opts.duration`; `"once"` needs the clip's length as `opts.duration` and ends after it (without a duration a one-shot holds its last frame). `opts.duration`: whole ms, 1 to 600000. `opts.cancel_on_move`: walking (W, A, S, D or the left stick) ends it. `opts.prop = {model = hex, bone = number}`: that object is in the hand on that bone while the clip plays and goes with it; the others see it when held items are on (client and server). The whole body plays it: the ped does not walk meanwhile. Others see it through the body pose when their copy of you has your model. Replaces what any resource played; bad options raise. | `anim.play(dict, "idle_a", {mode = "loop", duration = 30000, cancel_on_move = true})` |
| `anim.stop` | `blend?` | Boolean: whether this resource had a clip asked for or running, which then ends (blend 0 to 10, default 1). | `anim.stop()` |
| `anim.playing` | none | Boolean: this resource's clip is asked for or the game plays it. A stopped resource's clip ends with it. | `anim.playing()` |
| `waypoint` | none | Three numbers x, y, z or nil if unavailable. Read only; map z is not ground. | `local x,y,z = waypoint()` |
| `teleport.to` | `x, y, z, ground?` | Void. Request a move. Optional true ignores map height and requires a ground reading from above before landing. Finite numbers with magnitude below 100000 each, otherwise error. | `teleport.to(pos.x, pos.y, pos.z)` |
| `teleport.busy` | none | Boolean: move pending. | `teleport.busy()` |
| `teleport.sky_optional` | `may` | Void. Whether this player may turn the sky camera off with `skycam off` (otherwise it stays on); false again once off the server. The waypoint resource passes whether they are an admin. | `teleport.sky_optional(true)` |
| `teleport.player` | `who` | Void. Go near a player, as `/tp who` does: a name start or `#id`. Errors if empty. | `teleport.player("#5")` |
| `car_tool` | `action` | Only in car-tools. `fix` or `flip` for the car you drive; the result is shown as a notice. | `car_tool("fix")` |
| `car.repair` | none | Boolean, and why when false. Repairs the car you drive: its body, windows and doors. Only from the driver's seat of your own car, standing still, in free roam; otherwise false and a short reason. A car that isn't damaged is not touched (false, "The car is not damaged."): calling it every frame is safe. The body reads full on the next frames; read `car.health()` to see it. Queues nothing, so nothing to give back when the resource stops. | `car.repair()` |
| `car.flip` | none | Boolean, and why when false. Stands the car you drive back on its wheels, in place. Same rules as `car.repair`, and the car must be on its side or roof with no other player within 3 metres. | `car.flip()` |
| `car.health` | none | Table `{body, parts}` for the car you are in (any seat), or nil when not in one or it is wrecked. `body` is body health as the game reads it, 0 to 1. `parts` is a whole number of bits: broken windows from bit 0, broken doors from bit 8. Read only: there is no setter for body, engine or tank health, because setting body health again keeps a record in the game for good and engine health does not read back what was set. | `local h = car.health()` |
| `god` | `on` | Only in god. True makes your own character invincible until false, the resource stops or you leave the server; set again on a new character, and other players' hits aren't applied. Protection the game gave itself is left alone. The server's god resource lets only admins ask. Nil in older games. | `god(true)` |
| `god_state` | none | Only in god. Boolean: god mode is on now, as the game has done it. Nil while a change asked for is still pending (also an off the game hasn't managed yet). Missing in older games. | `god_state()` |
| `IsTitleOverlayOpen` | none | Boolean: title map/overlay state. | `IsTitleOverlayOpen()` |
| `ui.page` | `page?` | Client boolean. [F3 page](menu-pages.md) for this VM; nil removes. Reserved for the menu directory in peds. | `ui.page(nil)` |
| `ui.show` | `surface, columns, rows` | Boolean success. HUD unavailable while console open. Invalid surface raises. | `ui.show("left", 20, {{spans={{0,"Hi"}}}})` |
| `ui.hide` | `surface` | Void. Only clears a panel still owned by this resource. | `ui.hide("left")` |
| `ui.game_notice` | `kind, title, line?, seconds?` | The game's own notice: `big` (the headline in the middle, `line` under it), `toast` (a line on the right), `tip` (a box on the left), `card` (top right, `line` under the title) or `banner`. Posted next frame, in place of this resource's last one of that kind; up to 200 bytes a field, 30 s. True when this build has them; false means use `ui.notify`. An unknown kind raises. | `ui.game_notice("big", "GO!", "airport")` |
| `map.marks` | `list` or nil | Client. This resource's marks on the map, as `race.marks` takes them: up to 20 `{x,y,z,kind,label?}`; kind `next` or `finish` (each such mark, from any resource, gets its own checkpoint beam with its blip), `after`, `grid`, `start` or `organizer` (blips); label up to 32 characters. Only this player sees them. Nil or an empty list takes them off; they go when the resource stops. All resources share the 20 the game is given, in resource-name order. Boolean: false if unsupported (show the place another way). | `map.marks({{x=1,y=2,z=3,kind="next",label="Pickup"}})` |
| `health.set` | `n` | Client. Sets this player's own health to `n`, a number from 0 to 100000, capped at the character's maximum. A number above 0 is at least 1, so only `0` kills. Returns the health read back, or false in story mode, during a race, when the character's maximum cannot be read, or on a player who is dead, except `health.set(0)`, which leaves them dead and returns 0 (use `health.revive` to bring them back). `0` kills: the death is reported as any other (the server gets `died`), and the automatic respawn follows unless a resource holds it. A number out of range (negative, NaN, huge) raises. | `health.set(50)` |
| `health.revive` | `x?, y?, z?` | Client. Brings this player back from a death with full health, where they lie or at `x, y, z` (all three or none, each within 100000 of the origin; a part of a point raises). Seen as a normal respawn: the server gets `respawned` once and no automatic respawn follows. Boolean: false if the player is alive, in story mode or in a race, or the game did not bring them back. | `health.revive()` |
| `health.hold` | `on` | Client. `true` keeps this player down after a death instead of the automatic respawn after 5 s, until the resource calls `health.hold(false)`. A revive does not end a hold, so a hold not let go keeps the next death down too. Each death is kept down for at most 10 minutes, then the normal respawn comes. The hold goes when the resource stops or fails to start, when the player disconnects, and when the player's ped changes (another character or a model change); one resource letting go leaves another's hold. Boolean: false if there is no player yet. | `health.hold(true)` |
| `ui.notify` | `text, ms?` | Void. First 300 characters, 500–15000 ms, default 4000. | `ui.notify("Ready", 2000)` |

Surfaces: `left`/`menu` or `hud`/`right`. Width clamped to 4–120 columns. Up to 40 rows like `{band="title", spans={{0,"Score","good"}}}`. Bands: plain (default), title, selected, rule, head. First 32 spans per row: column 0–200, text up to 200 characters, optional colour (text, heading, dim, value, good, warn, accent, red or `{r,g,b}` with channels 0–255). Prefer ASCII for the fallback renderer.

### Input

Key and action presses are hidden by the console, menu, a capturing page or another resource taking text. Release claims when closing. For rebindable controls use action IDs, not literal keys.

| Function | Arguments | Result and limits | Example |
|---|---|---|---|
| `input.capture` | `on` | Void. Claim/release game input blocking for this resource. | `input.capture(true)` |
| `input.text` | `on` | Void. Claim/release typed text. | `input.text(false)` |
| `input.typed` | none | Consumes buffered text once; empty string without a claim or during page capture. Enter `\r`, Backspace byte 8, Escape byte 27. | `input.typed()` |
| `input.has_key` | `key` | Boolean: recognised key name, not whether held. | `input.has_key("enter")` |
| `input.pressed` | `key` | Boolean press edge; unknown key raises. Page keys also follow wheel during text entry. | `input.pressed("escape")` |
| `input.down` | `key` | Boolean held; unknown key raises. | `input.down("shift")` |
| `input.pad_pressed` | `name` | Boolean foreground controller press; unknown returns false. | `input.pad_pressed("a")` |
| `input.action_pressed` | `id` | Boolean keyboard or controller edge; unknown actions false. Page actions also follow wheel during text entry. | `input.action_pressed("accept")` |
| `input.action_pad_pressed` | `id` | Boolean controller edge only; unknown false. | `input.action_pad_pressed("back")` |
| `input.action_key` | `id` | DOM-style key string or nil for unknown action. | `input.action_key("chat")` |
| `input.action_types_nothing` | `id`, `pad?` | Boolean: the action's key types nothing (F1-F12), or with `pad` true its controller shortcut is held with LB or RB, so it reaches other resources while a box takes the typing; unknown false. | `input.action_types_nothing("spawn", true)` |
| `input.overlay_busy` | none | Boolean: input held, console/menu open or browser capturing. | `input.overlay_busy()` |
| `input.hide_pad` | `name, on` | Void. Keeps a gamepad button from the game (true) or gives it back (false), from every pad and the runner's keyboard stand-in alike; sixm's own reads still see it. `a`, `b`, `x`, `y`, `up`, `down`, `left`, `right`, `lb`, `rb`, `ls`, `rs`; unknown raises. Given back when the resource stops. D-pad up is the game's phone. | `input.hide_pad("up", true)` |

Actions: menu, console, ride, spawn, chat, command_chat, roster, talk, up, down, left, right, accept, back, secondary, tertiary, page_up, page_down, hotmic, voicemap.
Pad: a, b, x, y, up, down, left, right, lb, rb, lb+left, lb+right, rb+up, rb+down.
Keys (case-insensitive): ASCII letters and digits, f1–f12, enter/return, escape/esc, tab, space, backspace, up/down/left/right, pageup, pagedown, home, end, shift, ctrl, insert, delete, capital/capslock, lalt/alt, rshift, rcontrol, minus, equals, lbracket, rbracket, backslash, semicolon, apostrophe, comma, period, slash or /, grave/backquote or the backtick, numpad0–numpad9 and numpad followed by multiply, add, subtract, decimal or divide.

### Resource-specific bindings

The functions down to `race.world` are limited to the named resources. The rest require a declared page. A Windows client needs the browser helper and WebView2 to display it. Page requests expire after 15 seconds. Use JSON up to 32 KiB, depth at most 32 and up to 8192 nodes. Invalid messages may raise before sending.

| Function | Arguments | Result and limits | Example |
|---|---|---|---|
| `voice.wideband` | none | Void. Windows `voice` only; flags wideband support. | `voice.wideband()` |
| `voice.settings` | none | Void. Windows `voice` only; opens settings. | `voice.settings()` |
| `voice.talking` | `id?` | Windows `voice` only. Boolean: that player (yourself without `id`) talked a moment ago; false for someone you muted or without voice. | `voice.talking(3)` |
| `voice.mutes` | none | Windows `roster` only. Sorted muted ID list, nil without voice. | `voice.mutes()` |
| `voice.mute` | `id, muted` | Windows `roster` only. Boolean success; requires voice and a player in view. Session only. | `voice.mute(id, true)` |
| `chat.show_ids` | none | Only `chat`. Boolean: the player ticked Settings > Players > Show player IDs in chat. Read it each draw; older games lack it. | `chat.show_ids()` |
| `chat.set_tags` | `list` | Only `chat`. Void. Admins' tags for their nameplates, replacing the last list: up to 64 `{id, name, text, color={r,g,b}, bold}`; text 1-24 characters. A tag shows only while that ID has that name. Bad entries are left out; older games lack it. | `chat.set_tags({{id=5,name="Ann",text="[Admin]",color={230,60,60}}})` |
| `playerblips.enable` | `on` | Only `playerblips`. Boolean success; false if unsupported. Nearby players as a group, not custom coordinates. | `playerblips.enable(true)` |
| `race.marks` | `list` | Only `race`. Replaces its map markers with up to 20 `{x,y,z,kind,label?}`; kind `next` or `finish` (the one beam), `after`, `grid`, `start` or `organizer` (blips; `start` is a saved race's start, marked on the ground too; `organizer` is where a race organizer stands, the blip alone); label up to 32 characters. Boolean: false if unsupported. Bad entries raise. Removed when the resource stops. | `race.marks({{x=1,y=2,z=3,kind="next"}})` |
| `race.seat` | `object` or nil | Only `race`. Puts the player in the driver's seat of that shared car once it is here (tried for 20 s), after any move under way has landed, and starts its engine; once they have been in it, puts them back whenever they get out. Nil forgets it. True; a host with it draws only `next`/`finish` as beams. | `race.seat(102)` |
| `race.organizers` | `{ {x,y,z,heading?,model?}, ... }` | Only `race`. A person standing at each place (up to 64), facing `heading` (degrees, 0 north, counter-clockwise), of `model` (a hex hash; a raceway visitor by default). Each game makes its own within 120 m of its player, held still, unhurt and ignoring the world; the list replaces the last. Bad values raise. False where races are not supported; dropped when the resource stops. | `race.organizers({{x=0,y=6,z=30,heading=90}})` |
| `race.menu` | `{row, ...}, highlight?` or nil | Only `race`. The game's own list menu with these rows (1 to 12, shown in capitals), `highlight` from 1; nil closes it, and it closes when the resource stops. Each row lends a game label the game rarely shows while it is open. False where this build cannot show it, or after an open failed, so the caller draws its own; the resource reads the keys and moves the highlight itself. | `race.menu({"Airport", "Docks"}, 1)` |
| `race.menu_highlight` | `row` | Only `race`. Moves the open menu's highlight (from 1). False after an open failed. | `race.menu_highlight(2)` |
| `race.menu_ok` | none | Only `race`. False once an open of the game's menu failed. | `race.menu_ok()` |
| `race.focused` | none | Only `race`. The organizer the player is focused on now (its place in the `race.organizers` list, from 1: the game's interaction or lock-on target, or free aim at them), or nil. | `race.focused()` |
| `race.prompt` | `words, button?` or nil | Only `race`. The game's own button prompt with these words, on its use button (`"use"`, the default) or the one that focuses on a person (`"focus"`); nil takes it down, and it goes when the resource stops. False where this build cannot show one. | `race.prompt("Browse races")` |
| `race.organizer_prompt` | `words` | Only `race`. The game's own interaction on each organizer standing, with these words (up to 60 bytes), shown by the game when the player is near and turned to them; nil takes them off. Made again when the game drops one. Boolean: false where this build cannot make one. | `race.organizer_prompt("Browse races")` |
| `race.organizer_states` | none | Only `race`. Each organizer in the `race.organizers` list, in order: `"ready"` (standing, with the game's interaction on them where `race.organizer_prompt` asked for one), `"failed"` (the person could not be made, or the interaction could not be put on them), or `"waiting"`. | `race.organizer_states()` |
| `race.organizer_pressed` | none | Only `race`. The organizer (its place in the `race.organizers` list, from 1) whose interaction was pressed since the last call, or nil. | `race.organizer_pressed()` |
| `race.prompt_pressed` | none | Only `race`. Whether the prompt's button went down since the last call. | `race.prompt_pressed()` |
| `race.menu_pressed` | none | Only `race`. The game's menu button pressed since the last call while `race.menu` is open: `"up"`, `"down"`, `"accept"` or `"back"`; else nil. | `race.menu_pressed()` |
| `race.hold` | `bool` | Only `race`. True: the `race.seat` car is held still. Dropped when the resource stops. | `race.hold(true)` |
| `race.respawn` | `{x,y,z,heading}` or nil, `now?` | Only `race`. Where a racer who gets out of the `race.seat` car is put back: in it, repaired, still, on its wheels and facing `heading` (degrees, 0 north, counter-clockwise), engine on; not twice within 1.5 s. `now` true puts them there at once. A car past repair leaves them there on foot. Nil: put back in the car where it is. Bad values raise. Dropped when the resource stops. | `race.respawn({x=0,y=100,z=30,heading=90})` |
| `race.resets` | none | Only `race`. Two numbers: the resets done since the game started, and how many found the car past repair. | `local done, wrecked = race.resets()` |
| `race.hud` | `{progress, place, racers, ms, running?}` or nil | The race's numbers at the bottom right in the look of the game's race HUD: PROGRESS and its share (`progress`, 0 to 1), the place among the racers in a chequered box, and the clock (`ms`, running on by itself while `running`). Nil takes it away. True when drawn; false where sixm draws no overlay (show them another way). `race` resource only. | `race.hud({progress=0.75, place=1, racers=6, ms=74480})` |
| `race.lobby` | `{title, racers, ms?, total?}` or nil | Before the start: a box at the top right, under the game's money, in the game's look (a pink bar on its left): the race's title, how many racers are in, and a meter filling to the start `ms` away (of `total` the lobby is open), counting down by itself; no meter without `ms`. Nil takes it away, as `race.hud(nil)` does. True when drawn; false where sixm draws no overlay. `race` resource only. | `race.lobby({title="airport", racers=2, ms=40000, total=60000})` |
| `race.ghost_only` | `{number}` or nil | Only `race`. The race's cars (shared object ids, up to 64): `race.ghost` makes only these ghosts. Nil: any shared car here, as before. Dropped when the resource stops. | `race.ghost_only({102, 103})` |
| `race.ghost` | `bool` | Only `race`. True: every other shared car here (or each of `race.ghost_only`) passes through the race's car (or the one the player is in). False: each turns solid once it is 6 m from it. Dropped when the resource stops. | `race.ghost(true)` |
| `race.world` | `{hour, minute, weather?, traffic?}` or nil | Only `race`. Holds this game's time (stopped), weather and traffic (`traffic=false` clears it, and the game's own vehicles within 300 m) to the race's; nil gives back the server's. Weather is one of the server's names. Bad values raise. Dropped when the resource stops. | `race.world({hour=21, minute=30, weather="rain", traffic=false})` |
| `IsNuiReady` | none | Boolean: own page can take messages (loaded, or not loaded yet and loads on use). False while it loads, after a failure and before the browser started. See [NUI](../../NUI.md). | `IsNuiReady()` |
| `IsNuiFocused` | none | Boolean: own page holds focus. | `IsNuiFocused()` |
| `SendNUIMessage` | `value` | Success and nil, or false and error. Loads the page if needed; up to 64 messages (2 MiB) wait for it. | `SendNUIMessage({open=true})` |
| `SetNuiVisible` | `visible` | Boolean: applied. False hides the own page without unloading it; true shows (and loads) it. | `SetNuiVisible(false)` |
| `SetNuiRect` | `left, top, width, height, pinned?` | Boolean: applied. Places the own page in part of the window, fractions 0 to 1; pinned draws it above unpinned pages. No numbers: full-window again. Other numbers: false. | `SetNuiRect(0.75, 0, 0.25, 0.4, true)` |
| `SetNuiPersistent` | `keep` | Boolean: applied. True keeps the own page loaded (and loads it now); false lets it unload when idle. | `SetNuiPersistent(true)` |
| `SetNuiFocus` | `keyboard, cursor` | Success and nil, or false and error. Release with both false. | `SetNuiFocus(true, true)` |
| `SetNuiFocusKeepInput` | `keep` | Success and nil, or false and error. True removes explicit blocking, not keyboard duplication. | `SetNuiFocusKeepInput(false)` |
| `RegisterNUICallback` | `name, fn` | Void. Up to 128 distinct names; re-register replaces. Use 1–96 ASCII letters, digits, dots, underscores or hyphens, except `.` and `..`. Reply once with `cb(value)`. | `RegisterNUICallback("ok", function(data,cb) cb({ok=true}) end)` |

## Events

Register host events with `on`. Handler results are ignored except for `impact`. These are notifications, not a replay of current state.

| Event | Arguments | Result and limits | Example |
|---|---|---|---|
| `resource_started` | `name` | Both, only the starting VM after loading. Also on restart. | `on("resource_started", print)` |
| `resource_stopping` | none | Both, own VM before removal, including normal whole-server shutdown. Send final saves directly from this handler; do not wait for answers or start a thread. | `on("resource_stopping", fn)` |
| `player_joined` | `p` | Server player without position; client `{id,name}` entering view. | `on("player_joined", function(p) print(p.id) end)` |
| `player_left` | `p` | Similar departure record, not a final position. Client visibility changes need not be disconnects. | `on("player_left", function(p) print(p.id) end)` |
| `player_died` | `p, death` | Server: any player, when their game says they died. Client: other players only (the server does not send a player their own death). `death` is `{weapon, killer}`: `weapon` a numeric hash or 0 (may lose precision), `killer` the id of another player who is still in, absent otherwise. Notification only. | `on("player_died", function(p, death) print(p.id, death.killer) end)` |
| `player_respawned` | `p` | Same sides and limits as `player_died`, when their game says they are back on their feet. | `on("player_respawned", function(p) print(p.id) end)` |
| `tick` | none | Client frames, not a fixed rate. Use timers on the server. | `on("tick", fn)` |
| `server_notice` | `text` | Client receives a server notice line. | `on("server_notice", print)` |
| `nui_ready` | `reloaded` | Client, resources with a page: the page has loaded; `reloaded` is true when an earlier copy was unloaded (send its state again). | `on("nui_ready", function(again) end)` |
| `nui_unloaded` | none | Client: the page was unloaded (idle, or it failed); it loads again on use. | `on("nui_unloaded", fn)` |
| `impact` | `from, hit` | Server before forwarding an impact on another owner's entity. Return false to veto promptly; do not delay. | `on("impact", function(from, hit) if hit.kind=="push" then return false end end)` |

The game of the player who died reports `death.killer` and `death.weapon`, so treat them as a claim, not proof: check them against what the server knows before it counts for anything. A message from a connection the server no longer counts as the player's raises no event. The server passes on only a change of state and limits how often a player's deaths are passed on (a burst of 4, then one every 0.5 s), and a respawn follows every death it passed on while the player stays connected (a player who leaves raises `player_left`; one who reconnects raises `player_joined` again), so a repeated death or a respawn from a player who is not dead raises nothing. `p` is as in `player_joined`.

`hit.target` is `{player=id}` or `{object=obj}`. Fields: `kind`, `damage`, `weapon` (numeric hash or 0, may lose precision), `bone` (unknown −1), `at` and `impulse` (three-number arrays), `ragdoll`. Server range checks by kind: melee/push 12 m, vehicle 40 m, explosion 60 m, bullet/other 300 m. See [protocol](../../crates/larp-net/src/proto.rs) and [server](../../crates/larp-net/src/server.rs).

### Bundled resource events

These are conventions, not extra VM functions. They depend on the [shipped resources](../../apps/sixm-server/resources). Arguments shown at the listener; `src` is supplied automatically on the server. No handler return. For reserved traffic use passive handlers only, not synthetic reports or acknowledgements.

| Event | Arguments | Result and limits | Example |
|---|---|---|---|
| `chat:add` | `line` | Client. `{kind,text}` plus optional author, author_id, color, to, to_name, and tag `{text,color={r,g,b},bold}` (an admin's, shown before the name). Kinds say, near, me, whisper, server, system. Server send shown; local `emit` reaches only the same client VM. | `net.emit(id,"chat:add",{kind="system",text="Hi"})` |
| `chat:tags` | `list` | Client. Every admin's tag here, `{{id,name,text,color={r,g,b},bold}, ...}`, for nameplates: sent on joining and whenever it changes. | `net.on("chat:tags", function(list) end)` |
| `chat:suggestions` | `list` | Client. Array of `{name,help,usage,details,complete,after}` for the commands that player may use (an admin's include restricted ones), refreshed on join or chat start. Optional `after` maps a first value to Tab's words for the second, as /tag's `{colour={...},bold={"on","off"}}`; optional `player_first` lets the first value be a player's `#id` (Tab lists players after `#`), the words then following it. | `net.on("chat:suggestions", fn)` |
| `chat:message` | `src, text` | Server. Cleans UTF-8, caps at 200 characters, five-line burst then one per 1.5 s. | `net.on("chat:message", fn)` |
| `peds:open` | `src, ticket` | Server. Positive connected source; one decimal ticket string (1-9 digits); one response per 0.5 seconds per player. |
| `menu_select` | `id` | Client local, only to the page owner. Visibility never authorises gameplay. | `on("menu_select", print)` |
| `peds:pages` | `ticket, flags` | Client. One matching receipt within 3.5 seconds per open. Boolean true exposes a known local shortcut. Ignore late or duplicate replies. Never use this as shared authority. |
| `voice:join` | `id, channel` | Server, from another server script's `emit` (handled by `voice`). Same as `voice.join`. A player's client cannot send it: `on` hears server scripts only. | `emit("voice:join", id, 3)` |
| `voice:leave` | `id, channel` | Server, as above. Same as `voice.leave`. | `emit("voice:leave", id, 3)` |
| `save:hello` | `src` | Server. Requests free-roam restore, zone 0 only. | `net.on("save:hello", fn)` |
| `save:restore` | `saved` | Client. `{x,y,z,ped}` (ped optional) or false. | `net.on("save:restore", fn)` |
| `save:ped` | `src, ped` | Server. Marks ready; up to 16 hex digits or clears saved model. | `net.on("save:ped", fn)` |
| `sixm:mode` | `src, story` | Server. Story boolean for chat zones and handshake for traffic. | `net.on("sixm:mode", fn)` |
| `sixm:scene` | `src, alone` | Server. Story scene isolation boolean. | `net.on("sixm:scene", fn)` |
| `sixm:traffic` | `enabled` | Client. Traffic resource replies true. | `net.on("sixm:traffic", fn)` |
| `sixm:stats` | `src, line` | Server. Filtered stats string under 400 bytes. | `net.on("sixm:stats", fn)` |
| `sixm:flightreq` | `report` | Client. Bug report number as text, recorder request. | `net.on("sixm:flightreq", fn)` |
| `sixm:flight` | `src, id, why, n, text` | Server. Filtered strings up to 16/40/3/400 bytes; first 2500 accepted lines per sender per run. | `net.on("sixm:flight", fn)` |
| `sixm:crash2` | `src, id, code` | Server. Exactly two report fields, validated by `crash`. | `net.on("sixm:crash2", fn)` |
| `sixm:crashack2` | `id, code` | Client. Receipt for new or duplicate report. | `net.on("sixm:crashack2", fn)` |
| `sixm:fatal1` | `src, id, ts, basis, code, mod, off, client, host` | Server. Exactly eight fields, validated by `crash`. | `net.on("sixm:fatal1", fn)` |
| `sixm:fatalack1` | `id, code` | Client. Receipt for new or duplicate fatal report. | `net.on("sixm:fatalack1", fn)` |
| `race:starts` | `list, open` | Client, on joining and when races change. Each saved race's start `{name,x,y,z}`; `open` the name of the race taking racers, or false. | `net.on("race:starts", fn)` |
| `race:ask` | `src` | Server. Sends the asker `race:starts`; the client script asks when it starts. | `net.emit("race:ask")` |
| `race:open` | `src, name` | Server. Open the named race (or join it if it is the open one); the sender must be at its start. | `net.emit("race:open", "airport")` |
| `race:move` | `serial` | Client, to a racer near the grid. The server could not make their car that far from them (a server program that places a script's car only within 30 m): the client moves them to the grid now. | `net.on("race:move", fn)` |
| `god:set` | `on` | Client. From the god resource, only to an admin who asked: true or false for `god`. | `net.on("god:set", fn)` |
| `god:done` | `src, on, could` | Server. The game's answer to `god:set`, once `god_state()` shows it applied: `could` false when it has no `god`. Only says what chat reports; it never turns god mode on. | `net.emit("god:done", true, true)` |
| `god:hello` | `src` | Server. The game's god script started: an admin with god mode on is sent `god:set` true again. | `net.emit("god:hello")` |
| `race:car` | `serial, object` | Client, to a racer. The race's car the server made for them on the grid; the client seats them in it. | `net.on("race:car", fn)` |
| `race:track` | `serial, points, radius, grid, name, world` | Client, to a racer. Points `{x,y,z}` arrays, the first the start line; grid (this racer's own spot) an array or false; `world` `{hour,minute,weather,traffic}`. | `net.on("race:track", fn)` |
| `race:countdown` | `serial, ms` | Client. The start is `ms` after the server sent it. | `net.on("race:countdown", fn)` |
| `race:here` | `src, serial` | Server. The racer's game has landed them beside their grid spot: their car is made without waiting for their position. | `net.emit("race:here", serial)` |
| `race:hit` | `src, serial, index` | Server. A racer's claim to reach point `index` (2 is the first checkpoint); checked against the server's position for them. | `net.emit("race:hit", serial, 2)` |
| `race:progress` | `serial, next, ok` | Client. The next point to reach; `ok` false when a claim was refused. | `net.on("race:progress", fn)` |
| `race:back` | `serial, next` | Client, to a racer. The server sent them back (a teleport, or out of the race's car): reset now to the place before point `next`. | `net.on("race:back", fn)` |
| `race:wrecked` | `src, serial` | Server. The racer's car was past repair at a reset; the server makes a new one at their last checkpoint once they are near it. | `net.emit("race:wrecked", serial)` |
| `race:standings` | `serial, state, rows` | Client, every second. Rows `{id,name,place,cp,done,ms}`; `ms` false until finished. | `net.on("race:standings", fn)` |
| `race:finish` | `serial, id, name, place, ms` | Client, to every racer. | `net.on("race:finish", fn)` |
| `race:end` | `serial, reason` | Client. The race is over or you are out of it. | `net.on("race:end", fn)` |

`sixm:voice:wideband` with no arguments is handled by the network server directly, not a script event. See `voice.wideband()`.

## Compatibility manifest

Without `resource.toml`, the loader looks for `fxmanifest.lua` then `__resource.lua`. Starts automatically. The [reader](../../crates/sixm-script/src/fivem/manifest.luau) accepts arbitrary metadata, removes one trailing s, flattens lists and stringifies values. Only these keys have loader effects. Singular examples also accept plural lists (e.g. `client_scripts {"a.lua","b.lua"}`). Patterns use `*` within names and `**` across folders. Up to 4096 files scanned, descending 12 levels, skipping dot names, symlinks and node_modules. Only .lua scripts run. No cross-resource file loads, streaming packs or remote pages.

| Key | Effect | Example |
|---|---|---|
| `description` | First value for display. | `description "Counter"` |
| `version` | First value for display. | `version "1"` |
| `shared_script` | Load before side scripts on both sides. | `shared_script "common.lua"` |
| `server_script` | Server only. | `server_script "server/*.lua"` |
| `client_script` | Client only. | `client_script "client.lua"` |
| `file` | Browser asset if supported with page, otherwise client text if readable. | `files {"ui/*.css"}` |
| `ui_page` | First entry, local HTML only. | `ui_page "ui/index.html"` |
| `export` | Client global callable within this resource. | `export "count"` |
| `server_export` | Server counterpart, same restriction. | `server_export "count"` |
| `dependency` | Diagnostic only. Plural `dependencies` is read as `dependencie`. | `dependency "other"` |

## Compatibility events

Use `AddEventHandler`. No return expected. Start events fire in the order below, not as permission checks. The normal local event bridge also listens for SixM event names; use a native server handler for an impact veto.

| Event | Arguments | Result and limits | Example |
|---|---|---|---|
| `onResourceStart` | `name` | Both, own start. | `AddEventHandler("onResourceStart", print)` |
| `onResourceStarting` | `name` | Both, after start notification. | `AddEventHandler("onResourceStarting", print)` |
| `onServerResourceStart` | `name` | Server only. | `AddEventHandler("onServerResourceStart", print)` |
| `onClientResourceStart` | `name` | Client only. | `AddEventHandler("onClientResourceStart", print)` |
| `playerSpawned` | `data` | Client start, empty table, not an actual respawn detector. | `AddEventHandler("playerSpawned", fn)` |
| `onResourceStop` | `name` | Both, own stop. | `AddEventHandler("onResourceStop", print)` |
| `onServerResourceStop` | `name` | Server stop. | `AddEventHandler("onServerResourceStop", print)` |
| `onClientResourceStop` | `name` | Client stop. | `AddEventHandler("onClientResourceStop", print)` |
| `playerJoining` | `idText` | Server, numeric `source` and ID as text. | `AddEventHandler("playerJoining", fn)` |
| `playerDropped` | `reason` | Server, numeric `source` and fixed string `left`. | `AddEventHandler("playerDropped", fn)` |
| `chat:addMessage` | `message` | Client local or server-to-client. Converts args or template to a system line. | `TriggerEvent("chat:addMessage",{args={"Hi"}})` |
| `chatMessage` | `author, color, text` | Legacy system line; colour ignored. | `TriggerEvent("chatMessage","",{},"Hi")` |
| `__cfx_nui:<name>` | `data, cb` | Client callback-type bridge. Reply once. | `AddEventHandler("__cfx_nui:ok",fn)` |

## Compatibility functions

[The compatibility layer](../../crates/sixm-script/src/fivem/prelude.luau) replaces `on`, `emit`, `net`, `register_command` and player accessors with Lua-style entry points. Shared unless marked. Globals: `source` is the current caller (network sender on server, 65535 for server events on client; ordinary thread defaults 0 or empty string respectively), `_G` the resource environment and `json.null` the encoder sentinel. Examples use `res = GetCurrentResourceName()`. No databases, cross-resource exports or general game calls by hash.

### Threads and events

| Function | Arguments | Result and limits | Example |
|---|---|---|---|
| `Citizen.Wait` | `ms?` | Void. Yield a managed coroutine until a timer pass, default 0. | `Citizen.Wait(0)` |
| `Wait` | `ms?` | Void. Yield a managed coroutine until a timer pass, default 0. | `Wait(0)` |
| `Citizen.CreateThread` | `fn` | Void. Schedules coroutine via zero timer. | `Citizen.CreateThread(fn)` |
| `CreateThread` | `fn` | Void. Schedules coroutine via zero timer. | `CreateThread(fn)` |
| `Citizen.CreateThreadNow` | `fn` | Void. Starts now with current source. | `Citizen.CreateThreadNow(fn)` |
| `Citizen.SetTimeout` | `ms, fn` | Timer ID. Starts a coroutine when due. | `Citizen.SetTimeout(500,fn)` |
| `SetTimeout` | `ms, fn` | Timer ID. Starts a coroutine when due. | `SetTimeout(500,fn)` |
| `Citizen.ClearTimeout` | `id` | Void. Cancel timer. | `Citizen.ClearTimeout(timerId)` |
| `ClearTimeout` | `id` | Void. Cancel timer. | `ClearTimeout(timerId)` |
| `Citizen.Trace` | `text` | Void. Print without final newline. | `Citizen.Trace("ready")` |
| `Citizen.InvokeNative` | `...` | Always raises. No native hash dispatch. | `pcall(Citizen.InvokeNative)` |
| `promise.new` | `fn?` | Pending promise. Optional executor gets resolve and reject functions. | `promise.new()` |
| `promise:resolve` | `value` | Void. First settlement wins. | `p:resolve(1)` |
| `promise:reject` | `reason` | Void. First settlement wins. | `p:reject("closed")` |
| `promise:next` | `good?, bad?` | New promise settled from chosen callback or passed through. | `p:next(print,print)` |
| `Citizen.Await` | `p` | Yield until settled, return value or raise rejection. | `Citizen.Await(p)` |
| `AddEventHandler` | `name, fn` | Handler record for removal; local only unless network registered. | `AddEventHandler("ready",fn)` |
| `RemoveEventHandler` | `handler` | Void. Remove matching callback. | `RemoveEventHandler(handler)` |
| `RegisterNetEvent` | `name, fn?` | Enables incoming name; handler record with callback, nil without. Both aliases on either side. | `RegisterNetEvent("demo:ready",fn)` |
| `RegisterServerEvent` | `name, fn?` | Enables incoming name; handler record with callback, nil without. Both aliases on either side. | `RegisterServerEvent("demo:ready",fn)` |
| `TriggerEvent` | `name, ...` | Boolean, false if cancelled. Also forwards to other resources; cancellation does not retract that send. | `TriggerEvent("ready",1)` |
| `CancelEvent` | none | Void. Sets this VM's cancellation flag. | `CancelEvent()` |
| `WasEventCanceled` | none | Boolean cancellation flag since last local trigger. | `WasEventCanceled()` |
| `TriggerClientEvent` | `name, target, ...` | Server, void. Player ID or -1 for all. | `TriggerClientEvent("demo:ready",id,1)` |
| `TriggerLatentClientEvent` | `name, target, rate, ...` | Server, void. Rate ignored; ordinary send. | `TriggerLatentClientEvent("demo:ready",id,1000,1)` |
| `TriggerServerEvent` | `name, ...` | Client, void. Ordinary network send. | `TriggerServerEvent("demo:ready",1)` |
| `TriggerLatentServerEvent` | `name, rate, ...` | Client, void. Rate ignored. | `TriggerLatentServerEvent("demo:ready",1000,1)` |
| `RegisterCommand` | `name, fn, restricted?` | Void. Same args as native command callback, client source argument 0. Only literal true restricts on server. | `RegisterCommand("count",fn,false)` |
| `ExecuteCommand` | `line` | Void. Same side-specific routing as `execute`. | `ExecuteCommand("count")` |
| `RegisterKeyMapping` | `command, label, mapper, key` | Client, void. Keyboard only, label ignored. Plus commands pair with minus on release. | `RegisterKeyMapping("count","Count","keyboard","K")` |

### Data and metadata

KVP is separate from `store`. Keep the serialized map within 1 MiB. NoSync names are aliases, not distinct write modes.

| Function | Arguments | Result and limits | Example |
|---|---|---|---|
| `GetCurrentResourceName` | none | Own resource name, even for invoking resource. | `GetCurrentResourceName()` |
| `GetInvokingResource` | none | Own resource name, even for invoking resource. | `GetInvokingResource()` |
| `GetResourceMetadata` | `res, key, i?` | String or nil, own resource only; index starts at 0, default 0. | `GetResourceMetadata(res,"version",0)` |
| `GetNumResourceMetadata` | `res, key` | Count, zero if absent or not self. | `GetNumResourceMetadata(res,"version")` |
| `GetResourceState` | `res` | String started for self, missing otherwise. | `GetResourceState(res)` |
| `GetResourcePath` | `res` | Returns argument, not filesystem path. | `GetResourcePath(res)` |
| `exports` | `name, fn` | Void. Register locally; call with `exports[res]:count()`. | `exports("count",fn)` |
| `LoadResourceFile` | `res, path` | String or nil. Own resource only. Client bundle text; server regular non-hidden file up to 4 MiB. | `LoadResourceFile(res,"data.txt")` |
| `SaveResourceFile` | `res, path, data` | Boolean. Only own server data file up to 4 MiB, existing directory; json/txt/log/csv/md/cfg/ini/xml/yml/yaml. | `SaveResourceFile(res,"data.txt","ok")` |
| `GetResourceKvpString` | `key` | String or nil. | `GetResourceKvpString("label")` |
| `GetResourceKvpInt` | `key` | Floored number or 0. | `GetResourceKvpInt("n")` |
| `GetResourceKvpFloat` | `key` | Number or 0. | `GetResourceKvpFloat("n")` |
| `SetResourceKvp` | `key, value` | Void. Converts to string. | `SetResourceKvp("label","ok")` |
| `SetResourceKvpNoSync` | `key, value` | Void. Converts to string. | `SetResourceKvpNoSync("label","ok")` |
| `SetResourceKvpInt` | `key, value` | Void. Floors number; fallback 0. | `SetResourceKvpInt("n",2)` |
| `SetResourceKvpIntNoSync` | `key, value` | Void. Floors number; fallback 0. | `SetResourceKvpIntNoSync("n",2)` |
| `SetResourceKvpFloat` | `key, value` | Void. Numeric; fallback 0. | `SetResourceKvpFloat("n",1.5)` |
| `SetResourceKvpFloatNoSync` | `key, value` | Void. Numeric; fallback 0. | `SetResourceKvpFloatNoSync("n",1.5)` |
| `DeleteResourceKvp` | `key` | Void. Removes one key. | `DeleteResourceKvp("n")` |
| `DeleteResourceKvpNoSync` | `key` | Void. Removes one key. | `DeleteResourceKvpNoSync("n")` |
| `StartFindKvp` | `prefix` | Search handle over a snapshot of matching keys. | `StartFindKvp("ui:")` |
| `FindKvp` | `h` | Next key or nil. | `FindKvp(h)` |
| `EndFindKvp` | `h` | Void. Clears remaining matches. | `EndFindKvp(h)` |
| `GetConvar` | `name, default` | Returns supplied default unchanged. No configuration lookup. | `GetConvar("demo",0)` |
| `GetConvarInt` | `name, default` | Returns supplied default unchanged. No configuration lookup. | `GetConvarInt("demo",0)` |
| `GetConvarFloat` | `name, default` | Returns supplied default unchanged. No configuration lookup. | `GetConvarFloat("demo",0)` |
| `GetConvarBool` | `name, default` | Returns supplied default unchanged. No configuration lookup. | `GetConvarBool("demo",0)` |
| `SetConvar` | `...` | Void. Ignored. | `SetConvar("demo","1")` |
| `SetConvarReplicated` | `...` | Void. Ignored. | `SetConvarReplicated("demo","1")` |
| `GetGameTimer` | none | Integer elapsed resource milliseconds. | `GetGameTimer()` |
| `IsDuplicityVersion` | none | Boolean, true on server. | `IsDuplicityVersion()` |
| `GetGameName` | none | Fixed string `sixm`. | `GetGameName()` |
| `PerformHttpRequest` | `url, cb?` | Void. No network; schedules `cb(0,nil,{})`. | `PerformHttpRequest("example.com",fn)` |
| `joaat` | `text` | Signed 32-bit case-folded hash, not a SixM model ID. | `joaat("demo")` |
| `GetHashKey` | `value` | Number unchanged, otherwise joaat of string form. | `GetHashKey("demo")` |
| `json.encode` | `value` | JSON string, compatibility cleanup to 32 table levels. Nonfinite numbers become null. | `json.encode({n=1})` |
| `json.decode` | `text` | Value or nil on failure; pure coordinate tables can become vectors. | `json.decode("[1]")` |
| `math.tointeger` | `value` | Integral number or nil. | `math.tointeger("2")` |
| `math.type` | `value` | String integer or float, nil for nonnumber. | `math.type(2)` |
| `debug.traceback` | `message?` | Just message string or empty string. | `debug.traceback("here")` |
| `debug.getinfo` | `...` | Synthetic source table for this resource; line 0. | `debug.getinfo(1)` |
| `collectgarbage` | `mode` | 0 for count, otherwise nil. No collection control. | `collectgarbage("count")` |
| `vector2` | `x, y` | 2-vector. One scalar fills all components. | `vector2(1,2)` |
| `vec2` | `x, y` | 2-vector. One scalar fills all components. | `vec2(1,2)` |
| `vector3` | `x, y, z` | 3-vector. Accepts coordinates or vector parts. | `vector3(1,2,3)` |
| `vec3` | `x, y, z` | 3-vector. Accepts coordinates or vector parts. | `vec3(1,2,3)` |
| `vector4` | `x, y, z, w` | 4-vector. Missing parts default to zero after multiple arguments. | `vector4(1,2,3,4)` |
| `vec4` | `x, y, z, w` | 4-vector. Missing parts default to zero after multiple arguments. | `vec4(1,2,3,4)` |
| `vec` | `...` | Vector dimension from argument count clamped to 2–4. | `vec(1,2)` |
| `type` | `value` | Type string, including vector2, vector3 or vector4. | `type(vec2(1,2))` |
| `dot` | `a, b` | Scalar dot product (missing z,w treated as zero). | `dot(a,b)` |
| `norm` | `v` | Unit vector or unchanged zero vector. | `norm(v)` |
| `cross` | `a, b` | 3-vector cross product; needs x,y,z. | `cross(a,b)` |

### Server players

| Function | Arguments | Result and limits | Example |
|---|---|---|---|
| `GetPlayers` | none | List of player IDs as strings. | `GetPlayers()` |
| `GetNumPlayerIndices` | none | Player count. | `GetNumPlayerIndices()` |
| `GetPlayerFromIndex` | `i` | String ID or nil, zero-based. | `GetPlayerFromIndex(0)` |
| `GetPlayerName` | `id` | Name or nil. | `GetPlayerName(id)` |
| `GetPlayerIdentifiers` | `id` | Array with license-prefixed key or empty. Keep private. | `GetPlayerIdentifiers(id)` |
| `GetNumPlayerIdentifiers` | `id` | Zero or one. | `GetNumPlayerIdentifiers(id)` |
| `GetPlayerIdentifier` | `id, i?` | Identifier or nil, index defaults to 0. | `GetPlayerIdentifier(id,0)` |
| `GetPlayerIdentifierByType` | `id, kind` | Identifier or nil; only license available. | `GetPlayerIdentifierByType(id,"license")` |
| `GetPlayerEndpoint` | `id` | Always empty string. | `GetPlayerEndpoint(id)` |
| `GetPlayerPing` | `id` | Always zero. | `GetPlayerPing(id)` |
| `DropPlayer` | `id, why?` | Boolean kick result. | `DropPlayer(id,"Session ended")` |
| `IsPlayerAceAllowed` | `id, permission?` | Admin boolean only, permission ignored. Use numeric player IDs. | `IsPlayerAceAllowed(id,"count")` |
| `IsPrincipalAceAllowed` | `...` | Always false. | `IsPrincipalAceAllowed("group","count")` |
| `GetPlayerPed` | `id` | Synthetic player handle or zero. | `GetPlayerPed(id)` |
| `DoesEntityExist` | `e` | Boolean for synthetic player handles only. | `DoesEntityExist(e)` |
| `GetEntityCoords` | `e` | Position vector3, zero vector if unknown. | `GetEntityCoords(e)` |

### Client players and local marks

| Function | Arguments | Result and limits | Example |
|---|---|---|---|
| `PlayerId` | none | Local ID or 0. | `PlayerId()` |
| `GetPlayerServerId` | `i` | Nonnegative index unchanged, else 0. | `GetPlayerServerId(i)` |
| `GetPlayerFromServerId` | `id` | Visible ID or −1 for a missing player. Pass valid unsigned IDs. | `GetPlayerFromServerId(id)` |
| `GetActivePlayers` | none | Visible numeric ID list including self when present. | `GetActivePlayers()` |
| `NetworkIsPlayerActive` | `i` | Boolean, player record exists. | `NetworkIsPlayerActive(i)` |
| `GetPlayerName` | `i` | Name or literal `**Invalid**`. | `GetPlayerName(i)` |
| `NetworkIsSessionStarted` | none | Boolean, local record exists. | `NetworkIsSessionStarted()` |
| `DecorRegister` | `name, kind` | Void. Stores local registration, no replication. | `DecorRegister("active",2)` |
| `DecorIsRegisteredAsType` | `name, kind` | Boolean equality with registered kind. | `DecorIsRegisteredAsType("active",2)` |
| `DecorExistOn` | `e, name` | Boolean local mark present. | `DecorExistOn(e,"active")` |
| `DecorRemove` | `e, name` | Always true. Deletes local mark if present. | `DecorRemove(e,"active")` |
| `DecorSetBool` | `e, name, value` | Boolean success for registered name and nonzero entity. No type enforcement. | `DecorSetBool(e,"active",true)` |
| `DecorSetInt` | `e, name, value` | Boolean success, same local restrictions. | `DecorSetInt(e,"n",1)` |
| `DecorSetFloat` | `e, name, value` | Boolean success, same local restrictions. | `DecorSetFloat(e,"n",1)` |
| `DecorGetBool` | `e, name` | Stored value, default false. | `DecorGetBool(e,"active")` |
| `DecorGetInt` | `e, name` | Stored value, default 0. | `DecorGetInt(e,"n")` |
| `DecorGetFloat` | `e, name` | Stored value, default 0. | `DecorGetFloat(e,"n")` |

### Client pages and notices

With a page, native NUI limits and focus calls apply. Without one, message sends return false, callback registration and focus changes do nothing, `IsNuiFocused` returns false. Don't assume `IsNuiReady` or the uppercase callback-type alias exists without a page.

| Function | Arguments | Result and limits | Example |
|---|---|---|---|
| `SendNUIMessage` | `value` | Cleaned value to native page send; boolean and optional error. | `SendNUIMessage({open=true})` |
| `SendNuiMessage` | `text` | Decode JSON then send; boolean and optional error. | `SendNuiMessage('{"open":true}')` |
| `RegisterNUICallback` | `name, fn` | Void. Callback coroutine receives data and reply function; nil reply becomes empty table. | `RegisterNUICallback("ok",fn)` |
| `RegisterNuiCallback` | `name, fn` | Void. Callback coroutine receives data and reply function; nil reply becomes empty table. | `RegisterNuiCallback("ok",fn)` |
| `RegisterNuiCallbackType` | `name` | Void. Route to `__cfx_nui:` plus name. | `RegisterNuiCallbackType("ok")` |
| `RegisterNUICallbackType` | `name` | Void. Route to `__cfx_nui:` plus name. | `RegisterNUICallbackType("ok")` |
| `SetNotificationTextEntry` | `...` | Void. Reset notice buffer; arguments ignored. | `SetNotificationTextEntry("STRING")` |
| `BeginTextCommandThefeedPost` | `...` | Void. Reset notice buffer; arguments ignored. | `BeginTextCommandThefeedPost("STRING")` |
| `BeginTextCommandDisplayHelp` | `...` | Void. Reset notice buffer; arguments ignored. | `BeginTextCommandDisplayHelp("STRING")` |
| `SetTextComponentFormat` | `...` | Void. Reset notice buffer; arguments ignored. | `SetTextComponentFormat("STRING")` |
| `BeginTextCommandPrint` | `...` | Void. Reset notice buffer; arguments ignored. | `BeginTextCommandPrint("STRING")` |
| `AddTextComponentSubstringPlayerName` | `text` | Void. Append string form; no label lookup. | `AddTextComponentSubstringPlayerName("Ready")` |
| `AddTextComponentString` | `text` | Void. Append string form; no label lookup. | `AddTextComponentString("Ready")` |
| `AddTextComponentSubstringTextLabel` | `text` | Void. Append string form; no label lookup. | `AddTextComponentSubstringTextLabel("Ready")` |
| `AddTextComponentInteger` | `n` | Void. Append string form. | `AddTextComponentInteger(3)` |
| `DrawNotification` | `...` | Void. Flush plain notice, 5 seconds. Repeats within 3 seconds suppressed. | `DrawNotification()` |
| `EndTextCommandThefeedPostTicker` | `...` | Void. Flush plain notice, 5 seconds. Repeats within 3 seconds suppressed. | `EndTextCommandThefeedPostTicker()` |
| `EndTextCommandThefeedPostMessagetext` | `...` | Void. Flush plain notice, 5 seconds. Repeats within 3 seconds suppressed. | `EndTextCommandThefeedPostMessagetext()` |
| `EndTextCommandDisplayHelp` | `...` | Void. Same but 4 seconds. | `EndTextCommandDisplayHelp()` |
| `DisplayHelpTextFromStringLabel` | `...` | Void. Same but 4 seconds. | `DisplayHelpTextFromStringLabel()` |
| `EndTextCommandPrint` | `ms` | Void. Flush with `ui.notify` duration limits. | `EndTextCommandPrint(2000)` |
| `SetTextEntry` | `...` | Void. Clears buffer without drawing. | `SetTextEntry()` |
| `BeginTextCommandDisplayText` | `...` | Void. Clears buffer without drawing. | `BeginTextCommandDisplayText()` |
| `DrawText` | `...` | Void. Clears buffer without drawing. | `DrawText()` |
| `EndTextCommandDisplayText` | `...` | Void. Clears buffer without drawing. | `EndTextCommandDisplayText()` |
| `SetTextFont` | `...` | Void. Formatting stub; all arguments ignored. | `SetTextFont()` |
| `SetTextProportional` | `...` | Void. Formatting stub; all arguments ignored. | `SetTextProportional()` |
| `SetTextScale` | `...` | Void. Formatting stub; all arguments ignored. | `SetTextScale()` |
| `SetTextColour` | `...` | Void. Formatting stub; all arguments ignored. | `SetTextColour()` |
| `SetTextDropShadow` | `...` | Void. Formatting stub; all arguments ignored. | `SetTextDropShadow()` |
| `SetTextEdge` | `...` | Void. Formatting stub; all arguments ignored. | `SetTextEdge()` |
| `SetTextCentre` | `...` | Void. Formatting stub; all arguments ignored. | `SetTextCentre()` |
| `SetTextOutline` | `...` | Void. Formatting stub; all arguments ignored. | `SetTextOutline()` |
| `SetTextDropshadow` | `...` | Void. Formatting stub; all arguments ignored. | `SetTextDropshadow()` |
| `SetTextWrap` | `...` | Void. Formatting stub; all arguments ignored. | `SetTextWrap()` |
| `SetTextRightJustify` | `...` | Void. Formatting stub; all arguments ignored. | `SetTextRightJustify()` |
| `SetTextJustification` | `...` | Void. Formatting stub; all arguments ignored. | `SetTextJustification()` |

### Client game queries

Only with the [client game bindings](../../mods/sixm/src/fivem.rs). Use returned local handles, not server object IDs. `e` is an entity, `p` a ped, `v` a vehicle, `m` a model token. No more than 4096 entity handles at once. Missing handles generally yield zero, false or zero vectors. Check existence before interpreting a result.

| Function | Arguments | Result and limits | Example |
|---|---|---|---|
| `PlayerPedId` | none | Own ped handle or 0. | `PlayerPedId()` |
| `GetPlayerPed` | `id` | Ped handle or 0; negative ID means self. | `GetPlayerPed(id)` |
| `IsPedAPlayer` | `p` | Boolean, recognised player ped. | `IsPedAPlayer(p)` |
| `NetworkGetPlayerIndexFromPed` | `p` | Player ID or −1. | `NetworkGetPlayerIndexFromPed(p)` |
| `DoesEntityExist` | `e` | Boolean local handle valid. | `DoesEntityExist(e)` |
| `IsEntityAVehicle` | `e` | Boolean test for named entity type. | `IsEntityAVehicle(e)` |
| `IsEntityAPed` | `e` | Boolean test for named entity type. | `IsEntityAPed(e)` |
| `IsEntityAnObject` | `e` | Boolean test for named entity type. | `IsEntityAnObject(e)` |
| `GetEntityType` | `e` | Type number: 0 missing, 1 ped, 2 vehicle, 3 other. | `GetEntityType(e)` |
| `GetEntityCoords` | `e, ignored?` | World position vector3. | `GetEntityCoords(e,false)` |
| `GetEntityHeading` | `e` | Heading degrees in [0,360). | `GetEntityHeading(e)` |
| `GetEntityRotation` | `e, ignored?` | Degree vector3, fixed rotation order 2. | `GetEntityRotation(e,2)` |
| `GetEntityPitch` | `e` | Rotation x in degrees. | `GetEntityPitch(e)` |
| `GetEntityRoll` | `e` | Rotation y in degrees. | `GetEntityRoll(e)` |
| `GetEntitySpeed` | `e` | Scalar game speed. | `GetEntitySpeed(e)` |
| `GetEntityVelocity` | `e` | Velocity vector3. | `GetEntityVelocity(e)` |
| `GetEntityForwardVector` | `e` | Forward vector3. | `GetEntityForwardVector(e)` |
| `GetEntityHealth` | `e` | Integer health. | `GetEntityHealth(e)` |
| `IsEntityDead` | `e, ignored?` | Boolean dead flag. | `IsEntityDead(e,false)` |
| `GetEntityModel` | `e` | Numeric low-53-bit token, not full model hash. | `GetEntityModel(e)` |
| `GetOffsetFromEntityInWorldCoords` | `e, x, y, z` | World vector3 from local offset; each component finite and below 100000 in magnitude. | `GetOffsetFromEntityInWorldCoords(e,0,1,0)` |
| `HasEntityClearLosToEntity` | `a, b, flags?` | Boolean visibility, flags default 17. | `HasEntityClearLosToEntity(a,b,17)` |
| `GetModelDimensions` | `m` | Two vector3 bounds. Use a token returned by this VM. | `GetModelDimensions(m)` |
| `IsThisModelABoat` | `m` | Boolean model test. Unknown tokens return false. | `IsThisModelABoat(m)` |
| `IsThisModelACar` | `m` | Boolean model test. Unknown tokens return false. | `IsThisModelACar(m)` |
| `IsThisModelAHeli` | `m` | Boolean model test. Unknown tokens return false. | `IsThisModelAHeli(m)` |
| `IsThisModelAPlane` | `m` | Boolean model test. Unknown tokens return false. | `IsThisModelAPlane(m)` |
| `IsThisModelAJetski` | `m` | Boolean model test. Unknown tokens return false. | `IsThisModelAJetski(m)` |
| `IsModelAVehicle` | `m` | Boolean model test. Unknown tokens return false. | `IsModelAVehicle(m)` |
| `IsPedInAnyVehicle` | `p, ignored?` | Boolean, currently riding. | `IsPedInAnyVehicle(p,false)` |
| `GetVehiclePedIsIn` | `p, ignored?` | Current vehicle handle or 0, no last vehicle lookup. | `GetVehiclePedIsIn(p,false)` |
| `GetVehiclePedIsUsing` | `p` | Vehicle in use or 0. | `GetVehiclePedIsUsing(p)` |
| `GetVehiclePedIsEntering` | `p` | Vehicle being entered or 0. | `GetVehiclePedIsEntering(p)` |
| `IsPedGettingIntoAVehicle` | `p` | Boolean entry in progress. | `IsPedGettingIntoAVehicle(p)` |
| `GetPedInVehicleSeat` | `v, seat` | Ped handle or 0. Driver −1; passengers from 0. | `GetPedInVehicleSeat(v,-1)` |
| `IsVehicleSeatFree` | `v, seat` | Boolean; invalid seats false. | `IsVehicleSeatFree(v,0)` |
| `GetVehicleMaxNumberOfPassengers` | `v` | Passenger capacity clamped 0–15. | `GetVehicleMaxNumberOfPassengers(v)` |
| `GetVehicleClass` | `v` | List estimate, unknown model 1, no model 0. | `GetVehicleClass(v)` |
| `GetVehicleNumberPlateText` | `v` | Fixed empty string. | `GetVehicleNumberPlateText(v)` |
| `GetVehicleNumberPlateTextIndex` | `v` | Fixed 0. | `GetVehicleNumberPlateTextIndex(v)` |
| `IsVehiclePreviouslyOwnedByPlayer` | `v` | Fixed false. | `IsVehiclePreviouslyOwnedByPlayer(v)` |
| `IsPauseMenuActive` | none | Boolean title overlay state. | `IsPauseMenuActive()` |
| `GetGamePool` | `name` | Handle list within 424 m for CVehicle or CPed. CObject and unknown pools empty. | `GetGamePool("CPed")` |
| `FindFirstVehicle` | none | Snapshot cursor and first handle or 0. Object pool empty. | `FindFirstVehicle()` |
| `FindFirstPed` | none | Snapshot cursor and first handle or 0. Object pool empty. | `FindFirstPed()` |
| `FindFirstObject` | none | Snapshot cursor and first handle or 0. Object pool empty. | `FindFirstObject()` |
| `FindNextVehicle` | `h` | Boolean and next handle, false and 0 when exhausted. | `FindNextVehicle(h)` |
| `FindNextPed` | `h` | Boolean and next handle, false and 0 when exhausted. | `FindNextPed(h)` |
| `FindNextObject` | `h` | Boolean and next handle, false and 0 when exhausted. | `FindNextObject(h)` |
| `EndFindVehicle` | `h` | Void. Discard cursor. | `EndFindVehicle(h)` |
| `EndFindPed` | `h` | Void. Discard cursor. | `EndFindPed(h)` |
| `EndFindObject` | `h` | Void. Discard cursor. | `EndFindObject(h)` |

All five shape calls use the same approximate search, **including the radius slot**. Maximum segment length 1000; radius clamped 0–50 plus 1 unit tolerance. Mask bit 2 selects vehicles, 4 or 8 peds, −1 both. Optional requesting entity is excluded and adds a visibility check. Only the first eight candidates along the segment are considered. Not terrain collision. Read results promptly: adding a test when 64 are pending clears them.

| Function | Arguments | Result and limits | Example |
|---|---|---|---|
| `StartShapeTestCapsule` | `x1,y1,z1,x2,y2,z2,radius,mask,e?` | Single-use numeric result ID; extra arguments ignored. | `StartShapeTestCapsule(0,0,0,0,10,0,1,2,e)` |
| `StartShapeTestSweptSphere` | `x1,y1,z1,x2,y2,z2,radius,mask,e?` | Single-use numeric result ID; extra arguments ignored. | `StartShapeTestSweptSphere(0,0,0,0,10,0,1,2,e)` |
| `StartExpensiveSynchronousShapeTestLosProbe` | `x1,y1,z1,x2,y2,z2,radius,mask,e?` | Single-use numeric result ID; extra arguments ignored. | `StartExpensiveSynchronousShapeTestLosProbe(0,0,0,0,10,0,1,2,e)` |
| `StartShapeTestRay` | `x1,y1,z1,x2,y2,z2,radius,mask,e?` | Single-use numeric result ID; extra arguments ignored. | `StartShapeTestRay(0,0,0,0,10,0,1,2,e)` |
| `StartShapeTestLosProbe` | `x1,y1,z1,x2,y2,z2,radius,mask,e?` | Single-use numeric result ID; extra arguments ignored. | `StartShapeTestLosProbe(0,0,0,0,10,0,1,2,e)` |
| `GetShapeTestResult` | `ray` | Consumes ID. State (2 complete, 0 missing), hit integer 0/1, position vector3, fixed up vector, entity or 0. | `GetShapeTestResult(ray)` |

## Logical areas (native Luau server only)

These do **not** draw anything. A server can count arrivals even for old clients.
No client event can set membership. A position is not proof of legitimate travel;
do not grant a reward from this alone. No story-mode interface.

- `world.area(scope, pos, radius, mode)` returns a handle string for this resource load.
  Scope is exactly one of {all=true}, {zone=0}, {player=id}. A private area expires
  on leave or change of zone, even on a return trip. Position is {x=...,y=...,z=...}
  in metres, finite, each within +/-100000. Radius 0.5 to 100 m, three dimensions.
  Mode is "walk" (on foot), "drive" (accepted driver seat) or "any".
- world.inside(handle,id) reads sampled membership. Checks run up to five times a
  second. Enter at radius, exit beyond radius + 0.5 m or when the pose is over
  two seconds old, no longer visible or in the wrong mode. Dying exits, and coming
  back inside enters again. Fast crossings between
  samples may be missed. world.inspect(handle) gives kind, scope, pos, radius,
  mode, rev and status. world.move(handle,pos) starts a new membership revision.
  world.remove(handle) revokes it. Both return true on success.
- world.watch("enter",fn) and world.watch("exit",fn) each return an unsubscribe
  function. Register before creating areas; no history replay. One handler per
  event per resource. Exit reason "view_invalidated" is cleanup of an old view:
  never act on that player number. "outside_or_changed" includes removal or move.
  Stop/reload drops the whole load without callbacks. A handler error or overflow
  stops that resource. No emit/net binding to these callbacks.
- On failure: nil then invalid, missing, stale, forbidden, busy, limit, not_running
  or unavailable. Limits per resource/server: 32/256 areas, 512/8192 memberships,
  128/2048 transitions per sample, 128/2048 calls and 32/512 writes per second;
  1024 watchers across the server. Console command: resources.
- world.supports(id,"map") is false. world.marker(scope,posOrTarget,{icon="pin",
  colour="blue",label="Start"}), world.route(id,marker) and world.place(scope,
  pos,radius,mode) are reserved, returning nil,"unavailable" for well-shaped
  requests. No ground rings, icons, moving targets or routing yet.

~~~lua
if not world or not world.area then return end
local area
local off = world.watch("enter", function(h, id)
    if h == area and world.inside(h, id) then print("Arrived") end
end)
world.watch("exit", function(h, id, why)
    if h == area then print(why) end
end)
area = world.area({zone=0}, {x=0,y=0,z=0}, 5, "any")
if area then
    print(world.inspect(area).status)
    -- When needed: world.move(area, {x=2,y=0,z=0})
    -- To finish: world.remove(area); off()
end
~~~
