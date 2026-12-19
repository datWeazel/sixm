# Porting from FiveM

FasterMP runs FiveM resources as they are, as long as they only use what FasterMP has.
Most Lua works: threads, events, commands, timers, saved values and web pages.
The original game-changing natives are not interchangeable with FasterMP's APIs.
This page shows how to find what your script needs and adapt it. The
[script reference](reference.md) lists the compatibility calls and their limits.

FasterMP doesn't connect to FiveM. The script stays under its own licence, so
check that you may change it, and credit its author.

## 1. Try it first

1. Put the folder in your server's `resources/`, under the name its author gave it.
2. In the server's console type `refresh`, then `start <name>`.
3. Read the server's console. If a server script needs something FasterMP hasn't
   got, one line names all of it:
   `[name] its server scripts use what sixm doesn't have: ...`
4. Join, and press F9. The client scripts have a line of their own there:
   `[name] uses what sixm doesn't have: CreateVehicle, SetEntityCoords, ...`

No such lines? It may already work: try it. Otherwise look each name up in the
tables below.

Before you start, some scripts won't work whatever you do:

| It needs | Today |
|---|---|
| ESX, QBCore, ox_lib | not possible |
| `PerformHttpRequest`, so Discord webhooks | only to the hosts the server's owner allows in [`[network]`](../hosting/server-toml.md#web-requests-from-scripts-network); otherwise it fails with status 0. A redirect to another host is not followed unless the script asks ([Redirects](network.md#redirects)) |
| JavaScript or C# scripts | not run, only Lua |
| `stream/` (its own cars, clothes, maps) | only texture files (`.ztd`) are sent, and replace the game's own of the same name; the rest are not loaded |
| `@other/file.lua` in the manifest | not loaded; copy the file in |
| A `ui_page` on the web | only pages in the resource itself |
| More than 1,024 threads or timeouts waiting at once in one resource | refused: "too many timers at once"; the thread that hit it ends |

## 2. What works as it is

| | |
|---|---|
| Threads and time | `CreateThread`, `Wait`, `SetTimeout`, `Citizen.Await`, promises |
| Events | `AddEventHandler`, `RegisterNetEvent`, `TriggerEvent`, `TriggerServerEvent`, `TriggerClientEvent`, `CancelEvent` |
| Commands and keys | `RegisterCommand`, `ExecuteCommand`, `RegisterKeyMapping` (keyboard) |
| Players | `GetPlayers`, `GetPlayerName`, `GetPlayerIdentifiers` (`license:`, and `fluxer:` for a player signed in with Fluxer), `DropPlayer`, `IsPlayerAceAllowed` (true for FasterMP admins), `GetPlayerPing`, `GetPlayerTimeOnline`. `GetPlayerTokens` is an empty list: ban by identifier ([reference](reference.md#server-players)) |
| A player on the server | `GetEntityCoords`, `GetEntityHeading`, `GetEntityVelocity` and `GetEntitySpeed` on `GetPlayerPed(id)`, as their game last said: a claim, not proof |
| Routing buckets | `SetPlayerRoutingBucket`, `GetPlayerRoutingBucket`, their `Entity` kin for a player's ped, and `SetRoutingBucketPopulationEnabled`: FasterMP's zones |
| Joining | `playerConnecting` with `setKickReason`, `CancelEvent` and deferrals (`defer`, `done`) for whitelists, bans and queues: `source` and `GetPlayerIdentifiers` work before they are in. The joining game shows no `deferrals.update` text or cards ([reference](reference.md#compatibility-events)) |
| Deaths | `baseevents:onPlayerKilled` and `baseevents:onPlayerDied` on the server, from the player's own game (a claim, as `player_died`), and in that player's own game too, for their own death (`own_died`); `playerDropped` says why they went |
| Cars | `baseevents:enteredVehicle` and `baseevents:leftVehicle` on the server, for shared cars, from the seat the player's game reports (`player_car`); `entityCreated` and `entityRemoved` on the server, for shared cars (`object_created`, `object_removed`) |
| Exports | `exports("name", fn)` and `exports.other:name(...)` between resources on the same side: server to server, and game to game. Never across the network. See `exports` in the [reference](reference.md) |
| spawnmanager | `exports.spawnmanager:spawnPlayer`, `setAutoSpawn`, `setAutoSpawnCallback`, `forceRespawn`, `addSpawnPoint`, `removeSpawnPoint` and `loadSpawns` in the game, answered by FasterMP itself ([reference](reference.md#spawnmanager-exports)) |
| A database | `MySQL.*` (oxmysql's and mysql-async's names) and `exports.oxmysql:*` on the server, on the resource's own SQLite database (not with PostgreSQL): MySQL statements are translated ([database](database.md)) |
| Saved data | `SetResourceKvp` and the rest of it, `LoadResourceFile`, `SaveResourceFile` on the server |
| Settings | `GetConvar`, `GetConvarInt`, `GetConvarFloat`, `GetConvarBool`: the host's `[convars]` (server only) and `[convars_players]` (players too) tables in `server.toml` |
| State bags | `Player(id).state`, `LocalPlayer.state`, `GlobalState` and `AddStateBagChangeHandler`, as FasterMP's player data (`GlobalState` is player 0's, the server's own): the server's replicated sets reach every game. `Entity(e).state` isn't here yet ([reference](reference.md#state-bags)) |
| Pages | `SendNUIMessage`, `RegisterNUICallback`, `SetNuiFocus`, jQuery |
| Text | `chat:addMessage`; `chat:addSuggestion`, `chat:removeSuggestion` and `chat:clear` for the chat box ([reference](reference.md#bundled-resource-events)); help text and notifications come as FasterMP notices |
| Looking at the game | `GetEntityCoords`, `GetEntityHeading`, `GetEntitySpeed`, `GetEntityHealth`, `GetEntityMaxHealth`, `GetPedMaxHealth`, `GetEntityModel`, `GetVehiclePedIsIn`, `GetPedInVehicleSeat`, `IsPedInAnyVehicle`, `IsPedSittingInAnyVehicle`, `IsPedSittingInVehicle`, `IsPedInVehicle`, `IsPedOnFoot`, `IsPedDeadOrDying`, `IsPedRagdoll`, `IsPedMale`, `IsPlayerDead`, `GetVehicleBodyHealth`, the clock (`GetClockHours` and its kin), shape tests and their like |
| Your own character | `SetEntityCoords`, `SetPedIntoVehicle`, `TaskLeaveVehicle`, `SetEntityHealth`, `NetworkResurrectLocalPlayer`, `FreezeEntityPosition`, `SetEntityInvincible`, `SetEntityHeading`, `GetSelectedPedWeapon`, `GetCurrentPedWeapon`, `IsPedArmed`, `RemoveWeaponFromPed`, the ammo ones and their kin, for `PlayerPedId()` only, made from FasterMP's functions in section 3. `SetPlayerInvincible` takes the player, not the ped: `PlayerId()` (or -1). A seat only in a car the server shares |
| The car you drive | `SetVehicleEngineOn`, `SetVehicleFixed`, `SetVehicleDeformationFixed`; `SetVehicleDoorOpen`, `SetVehicleDoorShut`, `SetVehicleDoorsShut` and `GetVehicleDoorAngleRatio` (open or shut, not how far), also for a shared car by its network ID, with `car.door`'s rules; `SetVehicleIndicatorLights`, `SetVehicleLights`, `SetVehicleFullbeam`, `SetVehicleSiren`, `IsVehicleSirenOn` and `GetVehicleLightsState`, as `car.lights` for the car you drive ([reference](reference.md#client-changes-and-controls)) |
| The map | `RequestIpl` and its kin, `SetNewWaypoint`, `SetWaypointOff`, `IsWaypointActive`, and the waypoint as `GetFirstBlipInfoId(8)` |
| Animations, fades, wanted level | `TaskPlayAnim`, `StopAnimTask`, `ClearPedTasks`, `IsEntityPlayingAnim` and the anim dictionary calls for the player's own character; `DoScreenFadeOut`/`In` and their questions; `GetPlayerWantedLevel`, `SetPlayerWantedLevel`, `ClearPlayerWantedLevel`, `SetMaxWantedLevel` for `PlayerId()`; `StartScreenEffect`, `AnimpostfxPlay` and their stops, `SetTimecycleModifier` and its strength, as `screen.effect` and `screen.filter` (only the effects and filters those take); `ShutdownLoadingScreen` ([reference](reference.md#client-changes-and-controls)) |
| Ground markers | `DrawMarker`, called every frame as in FiveM, as FasterMP's `marker.set`: arrows and chevrons stand as a chevron, the rest as a cylinder, in the nearest of red, blue, green, yellow and white. Up to 32 a resource ([reference](reference.md#client-pages-and-notices)) |
| Controls | `IsControlJustPressed` and its kin: the key GTA V gives the control on a keyboard, so `38` is `E`. Mouse controls are never pressed. `DisableControlAction` for jump, enter, attack, aim, punches and the weapon wheel; `SetPlayerControl` and `IsPlayerControlOn` for `PlayerId()` |
| A shared car's ID | `VehToNet`, `NetworkGetNetworkIdFromEntity` and `NetToVeh`, `NetworkGetEntityFromNetworkId`: the object ID the server uses, and back. 0 for a street car or one not bound here |
| Cars on the server | `NetworkGetEntityFromNetworkId` and back, `GetVehiclePedIsIn`, `GetPedInVehicleSeat(veh, -1)`, `NetworkGetEntityOwner`, `GetEntityCoords`, `GetAllVehicles`, `DeleteEntity`: shared cars, by the network ID the game's `VehToNet` gives ([reference](reference.md#server-players)) |

Some answers are fixed: `GetPlayerEndpoint` is empty, a
car's plate is empty, and `GetGameBuildNumber` is 0, since this isn't GTA V:
a script that checks for a build takes its oldest path. `DrawText` does nothing: use a page or a notice.
`GetConvar` and its kin read the host's `[convars]` and `[convars_players]`
tables in `server.toml`
([settings for scripts](../hosting/server-toml.md#settings-for-scripts-convars)),
and give your default for a name the host did not set. A script in the game
sees only `[convars_players]`: a name from `[convars]` gives your default there. `SetConvar` is ignored.

## 3. What to use instead

The first rows also work under their FiveM names, for the player's own
character ([reference](reference.md#client-changes-and-controls)). The
FasterMP function says more: why a move or a seat was refused, and options
FiveM's don't have.

| FiveM | FasterMP |
|---|---|
| `SetEntityCoords(PlayerPedId(), ...)` | `teleport.to(x, y, z)` in the game |
| `RequestIpl`, `RemoveIpl`, `IsIplActive` | `map.load(name)`, `map.unload(name)`, `map.loaded(name)` in the game |
| `CreateVehicle` + `TaskWarpPedIntoVehicle` | `spawn_car(player, model)` on the server: it comes in front of them, and everyone sees it |
| `SetPedIntoVehicle(PlayerPedId(), vehicle, seat)` | `seat.put(car, seat)` in the game: seats are numbered as in FiveM (`-1` the driver), it waits for the car and tries for 20 s |
| `TaskLeaveVehicle(PlayerPedId(), vehicle, 0)` | `seat.leave()` in the game: your own player, out of the car they sit in, the game's own way |
| `DeleteEntity(vehicle)` | works on the server for a shared car; `remove_object(car)` is the same |
| `RemoveWeaponFromPed(PlayerPedId(), weapon)` | `weapon.remove(hash)` in the game, for your own player, on foot; `take_weapon(id, hash)` on the server, for any player, with the bundled weapons resource |
| `SetPlayerModel` | `skin.set(model)` in the game |
| `SetPedAmmo`, `AddAmmoToPed` | `ammo.fill(amount)` in the game, for the weapon in the player's hands |
| `GetAmmoInPedWeapon` | `ammo.count()` in the game, for the weapon in the player's hands |
| `SetPlayerRoutingBucket` | works; `set_zone(player, n)` on the server is the same |
| `weaponDamageEvent` + `CancelEvent` | works on the server, from `impact` ([reference](reference.md)), best effort: a hit not answered within 25 ms goes on; in a FasterMP resource, `on("impact", ...)` and return `false` |
| `IsControlJustPressed` | `input.pressed("e")` in the game, or `RegisterKeyMapping` |
| `DrawText`, `AddTextEntry` | `ui.show`, `ui.notify`, or a page |
| `GiveWeaponToPed` | `give_weapon(id, name)` on the server, with the bundled weapons resource |
| `AddBlipForCoord` | works as a point on the map, with its limits ([reference](reference.md#client-game-queries)): FiveM's sprite numbers and colours are not translated. The usual set-up calls (`SetBlipDisplay`, `SetBlipAsShortRange`, the name commands) go through, `GetBlipInfoIdCoord` reads its place back, and `SetBlipRoute` puts the waypoint on it until the route is turned off, the blip removed or the resource stops (`map.route`) |
| `SetPedComponentVariation`, `CreatePed`, `CreateObject` | nothing yet |

**Models are different.** This is another game: `sultan` isn't in it, and
hashes are 64 bits. Take one from the [`car`](../../apps/sixm-server/resources/car/server.luau)
resource's list.

**Places are different too.** A coordinate from Los Santos means nothing here.
Every saved position in the script needs a new one.

## 4. Port one: the meeting place

The folder [`examples/fivem_port`](../../examples/fivem_port) has a small FiveM
script in [`original/`](../../examples/fivem_port/original). `/setmeet` saves a
place, `/meet` goes there, `/meetcar` gives you a car. Start it, and FasterMP runs
it and saves the place. But `SetEntityCoords` and `CreateVehicle` aren't there,
so nobody moves and no car comes.

### The quick way: keep the script, change two lines

A FiveM **server** script can send an event to the other resources on its
server. [`examples/sixm_bridge`](../../examples/sixm_bridge) is a FasterMP resource
that listens, and does what the script can't. Copy it into `resources/`.

```diff
-    TriggerClientEvent('meetup:go', source, json.decode(saved))
+    local at = json.decode(saved)
+    TriggerEvent('sixm_bridge:teleport', source, at.x, at.y, at.z)
```
```diff
-    TriggerClientEvent('meetup:car', source, 'sultan')
+    TriggerEvent('sixm_bridge:car', source, '3d45e1e69ec09232')
```

The client script only moved people and made cars, so it can go. Everything
else stays as its author wrote it. That is
[`quick_port/`](../../examples/fivem_port/quick_port).

| The bridge's event | |
|---|---|
| `sixm_bridge:teleport` `(player, x, y, z)` | moves a player |
| `sixm_bridge:car` `(player, model)` | a car in front of them |
| `sixm_bridge:car_made` `(player, car)` | comes back when it's there; `car` is nil if it failed |
| `sixm_bridge:remove_car` `(car)` | takes it away |

Add your own to it the same way, for anything FasterMP's scripts can do. Players
can't send these events, only scripts on your server can.

### The full way: a FasterMP resource

Choose this when most of the script has to change anyway, or when you want
`ui`, `input` or `impact`. This is how the pieces map:

| FiveM | FasterMP |
|---|---|
| `fxmanifest.lua` | `resource.toml` |
| `RegisterCommand(name, fn, true)` | `register_command(name, fn, { restricted = true })` |
| `TriggerClientEvent(name, player, ...)` | `net.emit(player, name, ...)` |
| `TriggerServerEvent(name, ...)` | `net.emit(name, ...)` |
| `RegisterNetEvent(name, fn)`, using `source` | `net.on(name, fn)`; on the server `fn`'s first argument is the player |
| `AddEventHandler` / `TriggerEvent` | `on` / `emit` |
| `CreateThread` with `Wait(ms)` | `set_interval(ms, fn)` |
| `CreateThread` with `Wait(0)` | `on("tick", fn)` in the game |
| `SetResourceKvp` / `GetResourceKvpString` | `store.set` / `store.get`, tables too |
| `playerJoining` / `playerDropped` | `player_joined(p)` / `player_left(p)` |
| `chatMessage` (server) | `on("chat:said", ...)`: a line said to everyone, once the `chat` resource let it through; `CancelEvent` can't hold it back |
| `GetEntityCoords(GetPlayerPed(id))` | `player(id).pos` |

Put a `resource.toml` in the folder and FasterMP reads it as its own, even if an
`fxmanifest.lua` is still there. The result is
[`full_port/`](../../examples/fivem_port/full_port), which also takes a
player's old car away when they ask for a new one.

Keep the checks on the server. `/setmeet` is `restricted`, so only admins can
use it, and the server reads where the admin stands instead of asking their game.

## 5. Before you share it

- Start it and read the server's console and F9 once more: no missing functions, no errors.
- Join with a second person. Some things only break with two.
- `restart` it while people are in. Cars and pages should not stay behind.
- Name the original author and licence in your README.

Server resource database: MySQL query/single/scalar/insert/update/prepare/rawExecute/transaction, Async and Sync aliases, MySQL.ready and exports.oxmysql. See [database limits](database.md). These names alone do not implement ESX or QBCore.
