# Modding FasterMP

Start here. Pick the kind of mod you want to make:

| You want to | Make a | Written in | Who gets it |
|---|---|---|---|
| Change how a server plays: commands, rules, chat, menus, cars, saved data | **FasterMP resource** (this page) | Luau | everyone who joins, by itself |
| Use a script you have for FiveM | **FiveM resource**: [Porting from FiveM](fivem.md) | Lua | everyone who joins, by itself |
| Call the game's own functions (natives): map markers, spawning, weather | **Native mod**: [Native mods](native-mods.md) | Rust, C or C++ | only who installs it by hand |
| Show a shape of your own in place of a stock one (experimental) | **Own model**: [Own models](own-models.md) | a model file | only you, on your own PC |

Scripts can't call natives. They get the functions FasterMP gives them, which are
safe to run on anyone's PC. What isn't there yet needs a native mod, or a
request: open an issue that says what your script needs.

## Your first resource

You need a server on your own PC: see [Hosting](../../apps/sixm-server/HOSTING.md).
Make a folder `resources/hello` beside it with three files.

`resource.toml`
```toml
description = "Says hello"
version = "1.0"
server_scripts = ["server.luau"]
client_scripts = ["client.luau"]
```

`server.luau`, which runs on the server
```lua
on("player_joined", function(p)
	net.emit(p.id, "hello:welcome", "Welcome, " .. p.name .. "!")
end)

register_command("hello", function(source, args)
	local times = (store.get("times") or 0) + 1
	store.set("times", times)
	net.emit(source, "hello:welcome", "Hello number " .. times)
end, { help = "say hello" })
```

`client.luau`, which is sent to every player and runs in their game
```lua
net.on("hello:welcome", function(text)
	ui.notify(text, 4000)
end)
```

In the server's console type `refresh`, then `start hello`. Join, and type
`/hello` in the chat. After a change, `restart hello` sends everyone the new
scripts at once; nobody has to rejoin.

## What scripts can do

The [script reference](../../apps/sixm-server/resources/README.md) has every function. In short:

| | On the server | In the game |
|---|---|---|
| Talk to the other side | `net.emit(player, ...)`, `net.on` | `net.emit(...)`, `net.on` |
| Players | `players`, `player`, `kick`, `notice`, `is_admin` | `me`, `players`, `player` |
| Commands | `register_command`, admins only with `restricted = true` | `register_command` |
| Cars | `spawn_car`, `remove_object` | |
| Places | `set_zone` (a separate copy of the world) | `teleport.to`, `ped.face`, `ped.set` (hold still, hurt-proof, walking pace) |
| Looks | | `skin.set`, `skin.make`, `skin.reset`, `skin.preset` |
| Ammo | | `ammo.count`, `ammo.fill`: weapons arrive as the game gives them; the server decides when ammo comes |
| Map parts | | `map.load`, `map.unload`, `map.loaded` |
| Screen and keys | | `ui.show`, `ui.notify`, `input`, `screen.fade`, `screen.effect`, `screen.filter` |
| Camera | | `camera.set` (a still camera), `camera.clear` |
| Web pages | | an HTML page over the game: [NUI](../../NUI.md) |
| The game's phone | | apps of your own in it: [phone](game-phone.md) |
| Saved data | `store.get`, `store.set` | |
| Web services | `http.request`, `ws.connect`, only to hosts the owner allows: [network](network.md) | |
| Fights | the `impact` event; return `false` to cancel a hit | |

Not there yet: setting health, changing clothes, markers on
the map, and making people or props.

## Good to know

- **Check everything on the server.** A player can change their own game and
  send any event with any values. Use the `source` you are given, never a
  player id that the event claims.
- **Never put secrets in client scripts.** Every player has a copy of them.
- A script that runs too long is stopped: 100 ms a call in a game, 500 ms on
  the server. Memory ends at 64 MiB in a game and 256 MiB on the server.
- A player may send 60 events or commands at once and then 20 a second. The
  rest are dropped. Don't send one each frame.
- Scripts, pages and pictures a player downloads can be 6 MiB a resource, with maps and models on top up to 24 MiB in all.
- `spawn_car` needs the model's hash, 64 bits in hex. The built-in
  [`car`](../../apps/sixm-server/resources/car/server.luau) resource has a list to start from.
- **A table with no entries is sent as `{}`, not `[]`.** Luau has one empty
  table, so a list that happens to be empty arrives in JSON as an object
  (`{ slots = 3, chars = {} }` becomes `{"chars":{},"slots":3}`). A page that
  then calls `.findIndex`, `.map`, `.forEach` or `.length` on it stops with a
  JavaScript error and nothing shows. Guard what you read:
  `const chars = Array.isArray(data.chars) ? data.chars : [];` — the bundled
  pages do this (`chat/ui/chat.js`, `peds/ui/menu.js`, `roster/ui/roster.js`).
  A table whose keys are 1, 2, 3 in order is still an array, even with one
  entry; `json.encode({})` prints `{}` if you want to check.

## When it doesn't work

| What you see | What to do |
|---|---|
| `start` fails | The server's console says which file and line |
| Nothing happens in the game | Press F9: a client script's errors are there |
| You changed a file and nothing changed | `restart <name>` on the server |
| A new folder isn't found | `refresh` first |
| The mouse or keyboard is stuck in a page | Type `nui release` in the F9 console |

## Examples

| | |
|---|---|
| [`resources/chat`](../../apps/sixm-server/resources/chat) | commands, a text box, talking both ways |
| [`resources/car`](../../apps/sixm-server/resources/car) | cars for players |
| [`examples/nui_demo`](../../examples/nui_demo) | a web page in the game |
| [`examples/phone_demo`](../../examples/phone_demo) | apps in the game's own phone, menus included |
| [`examples/sixm_bridge`](../../examples/sixm_bridge) | does what FiveM scripts can't, for them |
| [`examples/fivem_port`](../../examples/fivem_port) | one FiveM script, ported two ways |
| [`examples/native_mod`](../../examples/native_mod) | a native mod with a menu, a map marker and a car |
