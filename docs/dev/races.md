# Races

Car races between players. An admin defines a race once (track, car, time, weather) and the server keeps
it. Its start is on everyone's map; whoever goes there opens it, the chat calls the others, and the
racers race in their own copy of the world, in the race's car, time and weather, through the game's own
checkpoint beams, while the server announces the finish order. This note says what the game offers for
races, what SixM uses of it, and how a race stays the same for everyone. Playing one is in
[commands](../players/commands.md#races).

A race's copy of the world is for its racers only. The server never passes on a hit from one copy of
the world to another, so the race refuses the rest itself (`on("impact")`):
- Nobody shoots, punches or blows up a racer or a race car: not a racer, and not anyone else.
- Racers' cars still bump and push each other.

Once a second, anyone in a race's copy of the world who isn't racing in it is sent back to the rest of
the world. That covers someone left there by a restart of races, or by a return that went wrong.

## What the game offers

The question was whether SixM can drive the game's own race system (the checkpoints, race blips,
countdown and positions its missions use) instead of building races. Findings, from the native catalogue
([reference](../../crates/larp-mod-api/natives/reference/README.md)), the title and earlier research:

| Piece | In this build | Used |
|---|---|---|
| Map markers (blips) | `BLIP_ADD_FOR_COORDS`, `BLIP_ADD_MODIFIER`, `SET_BLIP_COORDS`, `DOES_BLIP_EXIST`, `REMOVE_BLIP` and the label call `6D506409F43F5177`. Proven in play by [player blips](../../mods/sixm/src/playerblips.rs). | Yes |
| Blip looks | A style is the hash of its name: `blip_style_companion` is `19365607`, `blip_style_objective` (the place a mission sends you next) `1857A152`, read off the game's own mission blips. The game's race blips (the blue pin with the chequered flag and clock, as Gellhorn Raceway's) are style `C277C3A0` with sprite `7FEC961B` set by `SET_BLIP_SPRITE`, read off one in the blip pool with `blipstyle list`; the style alone draws a plain dot. The game makes a blip for any style hash, so only the map tells a real one. | `blip_style_objective` for checkpoints and the grid; the race look for each saved race's start, which also has the game's pink cylinder standing on the ground there (`script_markers::MODEL_CYLINDER_PINK`), or for its organizer where one stands (no cylinder) |
| GPS route | Read only: `IS_WAYPOINT_ACTIVE`, `_GET_WAYPOINT_COORDS` (used by `/tp` on its own), `GET_GPS_BLIP_ROUTE_FOUND` and `_LENGTH`. Nothing named sets a waypoint or gives a blip a route; a route flag (`0x400`) was seen in a map structure, not a native. | No |
| 3D checkpoints | `_CREATE_MARKER` (`3EE3A8EDB00C611A`) and `_REMOVE_MARKER` (`AD5DE3C4D6CD6A2C`), named in the public [GTA VI hash database](https://github.com/NotHGM/gta6-hash-database). Kind [2] is the game's race checkpoint: the tall pink beam with its distance, plus its own map blip ("Checkpoint", or the flag of "Finish Line"). See [below](#the-games-race-checkpoints). (`DB107A3FA834D989` turned out to be `ADD_DECAL`.) | Yes |
| Countdown, race HUD | No named scaleform or movie natives. The title holds no race strings in the clear. | No |
| Race missions | Mission scripts are in `script.rpf`, compressed. SixM can resume the story and end a script thread, not start or drive a mission script. | No |

So the game's race pieces that SixM can call today are the map markers and the race checkpoints. The rest is not reachable yet:
it needs natives found in the title and checked in the game first (see
[native mods](../modding/native-mods.md)). The design keeps each of them behind the engine, so a later
build can swap SixM's own drawing for the game's without changing the race or the network.

## Who owns a race

The server. Races are the bundled `race` resource ([server](../../apps/sixm-server/resources/race/server.luau),
[client](../../apps/sixm-server/resources/race/client.luau)), not a core feature:

- It needs no change to the protocol: it uses the resource events every build already carries.
- A host can stop, replace or edit it like any resource. Saved races live in its `store.json` (`races`,
  and `tracks` from the first version), so they outlast restarts. Races that come with the server are in
  [`races.luau`](../../apps/sixm-server/resources/race/races.luau) (`BUNDLED_RACES`, stored as `/race
  save` stores them; today Gellhorn Raceway's, `gellhorn`): they come after the host's own and never
  count against the 16; `/race list`, the map and opening are the same 16. One saved under the same name replaces it,
  and `/race delete` keeps it deleted on that server (`races` holds the name as false).
- Its rules can be tested without the game ([tests](../../crates/sixm-script/tests/race.rs)).

The server holds the saved races, each admin's draft, and the one race being run: its definition, who
opened it, its zone, the racers in join order with where each came from, the state, the start time and
each racer's next checkpoint, finish place and time. Clients hold a copy to draw.

## A race, step by step

States: **lobby** (racers joining), **countdown**, **running**, then it closes with the results.

1. **Definition.** Only admins (`is_admin`) define races: `/race new <name>` starts a draft, `/race cp`
   adds the admin's position as the next point (20 m apart at least, 64 points at most; point 1 is the
   start line, the last the finish), `/race car`, `/race time`, `/race weather` and `/race ghost on|off` (a ghost race: no collisions
   between the racers' cars the whole way, sent as `ghost` in the track's settings) set the rest, and
   `/race save` stores it. Up to 16 races; every change of the list goes to every player (`race:starts`:
   each start line, and the race now taking racers), as does the list on joining. While a definition is
   open, the admin's game is told its name and count (`race:draft`, nil once saved) and shows them; E
   (or D-pad left) there sends `race:cp`, which the server takes as `/race cp` at the admin's position on the
   server, from admins with an open definition only.
2. **Opening.** Where the host has `race.organizers`, a person stands at each race's organizer spot
   (`race:starts` gives each start its `organizer` {x, y, z, heading}, where `/race organizer` put it
   or beside the start line, and what to show: checkpoints, car, time, weather, ghost). Races whose
   spots are within 4 m share one. The host makes each ped itself when its player comes within 120 m
   (a script's ped, which the shared population leaves alone). Its id never comes back from
   `CREATE_PED`, so it is the one new ped of that model within 1.5 m of the spot that belongs to this
   script and is no other part of sixm's (another player's copy, a shared person); with two that could
   be, neither is touched and that organizer is left out. The host keeps them in the order of the
   script's list, which is how the script numbers them, and drops a press from before the list
   changed. A person still on the way when their organizer is no longer wanted (or the resource
   stops) is looked out for and removed when they come, for up to 6 s. A person is only ever deleted
   1.5 s or more after they were found, and only if no other part of sixm has them by then (another
   player's copy can be registered a moment late): one that turns out to be is let go as the game
   had them, at any time while held, and never deleted. It frees it to settle, then freezes it,
   unhurt and deaf to the world; it goes past 160 m. The organizer is then the race's marker: its blip
   (the race look, an `organizer` mark: "Race: airport", or "Races: 2" for a shared one) is on the
   person, and nothing stands on the ground at the start. A race without an organizer, or a host that
   cannot stand them, keeps the blip and pink cylinder at its start. Until an organizer is known to
   work (`race.organizer_states`: "ready" once standing, with the game's interaction on them where
   that is used), E at the start line opens their races as before; one that could not be made
   ("failed") has the marker back at the start. Within 3 m, E browses that organizer's races
   (the game gets no keys meanwhile): Up/Down choose, E starts or joins the one chosen, Esc leaves.
   Where the host has the game's interactions (`race.organizer_prompt`, `race.organizer_pressed`), each
   organizer has the game's own interaction on them, "Browse races", which the game shows as on its own
   people (near them and turned to them); pressing it opens their races in the game's list menu (or
   sixm's panel, without one), which stays open within 8 m. In a race, or defining one, they have none.
   Otherwise, where the host has the game's prompts and list menu (`race.prompt`, `race.focused`, `race.menu`), it
   goes as with the game's own people instead: near them, the game's prompt to focus on them (the aim
   button); focused, "Browse races" on its use button, which opens their races in the game's list menu
   (up to 12; an organizer with more lists them all in sixm's panel), chosen with its menu buttons (or
   the arrows, Enter and Esc; a press read both ways within 0.15 s counts once, and none while chat
   or another of sixm's pages has the keyboard; a list that grows past 12 while open goes on in
   sixm's panel), the chosen one's details in
   the game's tip. The game keeps its keys. Where any of that is missing or fails, it is sixm's panel.
   Older hosts get the prompt at the start line instead: "Press E to start it" (within 8 m). E sends `race:open`;
   the server checks the sender is within 70 m of that start or of its organizer, wherever they stand,
   by its own position (10 m and the usual 60 m of slack), that no other race is on, and opens it. It tells everyone in chat, and again 15 s
   before the count. Pressing E at the open race's start, or `/race join` anywhere, joins it.
3. **Joining.** The server notes the racer's zone and moves them to the race's own (`0x52430000` plus the
   race's number): to the network that is leaving one copy of the world for another, so the players not
   in the race, and their cars and traffic, go from the racer's game. The racer gets the track, their
   grid spot and the race's world (`race:track`). Within 120 m of the grid spot (as from the organizer)
   the client stays where it is and says so at once (`race:here`): the racer is put in the car where
   they stand (the server places a script's car up to 150 m from the player; before 2026-12-14, 30 m:
   there the race's script finds no car made and says so, `race:move`, and the client moves to the
   grid at once; a client still near with no car 3 s on is moved there too). A move would hold the car back until it has settled (6 s after landing), because a game
   makes no shared thing, not even its own race car, while a teleport is under way: 10 to 12 s from E
   to the seat on build 190, about 2 s without it. Should they still not be in the car 6 s after it came,
   they are moved to it after all. Further away the client moves 3 m beside the grid spot. From this
   build a game makes a car of its own that a script asked for within 30 m while the move settles
   (once the ground has carried it), and `race.seat` waits for the move to land, so the script seats at
   once and the car is there about 2 s after landing instead of 6 s or more. A move that
   does not start (one asked while the game has not confirmed the seat of a car the racer is in is
   refused, and the script is not told) is asked again every 2 s, up to six times, and then the racer
   is told to leave and join again; on build 190 they had to do that by hand. A move ends on arrival, settled or not, and at GO: seated during the settle, a racer may drive off before it ends, and a move asked again then would put them back at the start. The client also
   holds the race's time (clock stopped), weather and no traffic through `race.world`, for that game only.
   No traffic means the game makes none, and the host takes away the game's own vehicles (traffic,
   parked cars, the airport's planes) within 300 m of the racer, up to eight a second. It keeps the last
   car the player sat in that is not shared (their own, left at the start): their own cars read the
   same population types as the game's, so the type alone does not tell them apart.
   The race's zone also takes none of the racers' street life (`set_zone_ambient(zone, false)` when the
   race opens, on again when it ends): the server refuses a racer's game's people, traffic and parked
   cars there and names no one to run a shared population, and a game holding a race without traffic
   shares none and takes back what it had shared. Until 2026-12-14 every racer's game went on sharing
   what stood around it into the race while the host cleared it: see "Cars out of place in a full
   race" below.
4. **Grid and car.** Each racer has a grid spot of their own, facing the first checkpoint: two
   columns 2.5 m either side of the line through the start, the first row 6 m behind it and one
   every 8 m back. A racer gets the lowest spot nobody in the race has and keeps it, so nobody's car
   moves when another leaves. One spot for all did not work: a game makes no shared car while another
   vehicle stands within 2.5 m of where it goes, so every car but the first waited as "occupied"
   (seen at Gellhorn on build 190). Once the server has the racer within 150 m of it (near enough
   that their game has the world there: at once, from an organizer close to the start), or their game
   says it has landed them beside it (`race:here`), it makes the race's car there. The latter is for
   racers joining from further away: no position is sent while a move lands and settles, which kept
   the car about 4 s behind the landing (10 s after pressing the organizer, seen on build 190). Their
   game seats them only once its own move to the grid has landed. The car faces up the track
   (`spawn_car` with `handoff` and `at`) and is held by the resource; the server tells the racer which
   object it is (`race:car`). Their game puts them in the driver's seat
   (`race.seat`) and starts the engine; until GO, a racer who gets out is put back in it where it is.
   A game makes at most 100 cars for scripts, and each copy of another game's car is one. When a
   game is that full and refuses a player's car (a racer's own, another racer's), it takes away the
   farthest copies of other games' street and parked cars that nobody drives, four a second, and
   makes those again no sooner than 30 s later. A busy server once left a racer with no car at all
   (2026-12-14). Players' cars and the game's own shares stay.
   The car is held still until GO (`race.hold`), so nobody jumps the start. Before it is held, the
   host sets it down on the ground found under it, from 4 m above to 12 m below: every grid spot has
   the start line's height, so on a bumpy track (a dirt bike course) a row behind could hang in the
   air until GO, or sit in a bump. A car whose ground has not loaded in 3 s is held where it is. A
   reset is put on the ground under its point the same way. From joining until 10 s
   after GO the other racers' cars are ghosts to theirs (`race.ghost`): they pass through it. Only the
   race's cars: the server sends every racer their object ids whenever they change (`race:cars`), and
   the host makes only those ghosts (`race.ghost_only`); other cars about stay solid. After
   that each pair turns solid once the two cars are 6 m apart, so nobody is made solid inside another
   car.
5. **Countdown.** 60 s after opening (or at `/race start` by whoever opened it, or an admin), once
   every racer sits in their car, the server sets the start time. A racer still getting there (their
   car not made, or not in it where the server knows which car a player is in) holds the start up to
   20 s more, which the chat says and the lobby's time shows; the count begins as soon as the last
   one is in. That wait takes no one new: `/race join` and E at the start are refused, and the
   starts list stops naming the race as open, since a newcomer could not load in by then. Then it sets the start time on its clock and sends every racer the delay (`race:countdown`). A client starts
   its own count from when that arrives, less half its round trip, so everyone sees **GO** at about the
   same moment, give or take how much the round trip varies. The server ignores any claim before its own
   start time, so a client's clock cannot start early.
6. **Checkpoints.** A client checks its own car against its next checkpoint every frame (12 m across,
   15 m up or down) and says so (`race:hit` with the point's number). It moves its markers on at once.
   The server accepts the claim only for that racer's next point, after the start, from the race's zone,
   and with the position the server already has for them within 60 m more than the radius (it trails a
   fast car). Once the server has seen the racer drive the race's car, it also refuses a claim made out
   of it (on foot, a passenger, or in another car). It answers with the racer's next point
   (`race:progress`); a refusal puts the client back.
7. **Resets.** From GO the client gives its host the place a racer goes back to (`race.respawn`): the
   last checkpoint the server has accepted, facing the next one, or the grid before the first. A racer
   who gets out of the race's car (stuck, upside down, or past a checkpoint they missed) is put back
   there at once, in the car, repaired (`SET_VEHICLE_FIXED`), still and on its wheels, with the engine
   running; for 3 s the other cars are ghosts to it, so nobody lands inside another car. A car past
   repair (or gone) leaves the racer there on foot: the client says so (`race:wrecked`), and once the
   server has them within 20 m of that point it makes a new car there (`race:car`), at most one every
   5 s.
8. **Watching.** While the race runs the server checks each racer every 250 ms against the position it
   already has for them. A move of more than 130 m a second plus 40 m (no race car is that fast: a
   teleport) is sent back (`race:back` with the next point; the client resets at once), unless it lands
   within 30 m of the grid or a checkpoint already passed, where a reset puts racers. So is a racer out
   of the race's car, or in another, for 3 s, once the server has seen them in theirs: the check needs
   the shared car a player is in, which only clients that say so give (`car` in the player record).
   The server's log names whoever it sends back, and why. The checks rest for 3 s after a send-back.
9. **Positions.** Every second the server ranks the racers (finished by place, then the most
   checkpoints, then the closest to their next) and sends the table (`race:standings`); in the lobby,
   with the seconds until it closes after it (a client from before that reads the rest as ever).
10. **Finish.** The last checkpoint's accepted claim records the time on the server's clock from the
   start. Each finish goes to every racer (`race:finish`) as it happens. When all are in, two minutes
   after the winner, or after 30 minutes, the results go to the chat and the race ends (`race:end`).
11. **Home.** A racer who leaves the race, or is in it when it ends, loses the race's car and goes back to
   the zone they came from, and the client gives the world back to the server. One who leaves the
   server mid-race is put back in their zone when they return (by key).

Racers who leave the server or the race's zone are out; the race goes on while anyone is in it.

## The game's race checkpoints

Read from the title's handlers (this build) and tried in the game with the console's `marker` command.
`_CREATE_MARKER` takes one pointer, to a typed script object, and returns an int handle. The object's
first word points at its type's table, whose word at +10h is a 64-bit type id; the fields follow. The
title reads them with aligned 16-byte loads, so the object starts 8 bytes past a 16-byte boundary. There
are five kinds; [`script_markers.rs`](../../mods/sixm/src/script_markers.rs) lists their fields.

Kind [2] (type id `E13A804E0E7E7522`) is the race checkpoint:

| Field | What it does (seen in the game) |
|---|---|
| +8 position | Where it stands. |
| +18 byte | 1: the finish (the map shows the chequered "Finish Line"). |
| +19 byte | 0: the game adds a trigger and takes the checkpoint away when the player reaches it. Races set 1, because the server decides. |
| +1A byte | 1: the beam stands in the world, with the distance on top; 0: on the map only. |
| +1C float, eight optional floats | Not needed: unset, the game's own marker settings give the look. |

Kind [0] (type id `5BEAAD65474B79D6`) draws one of the title's marker models: +8 the model's name hash,
+18 position, +28 colour hash (`color_red` by default), +38 a turn in degrees about x, y and z, +48 scale,
+58 alpha. `_CREATE_MARKER` turns the object into the title's own (at `29EB250`), whose first virtual
(`2D10300`) accepts it only when the name is in the title's marker model list: a sorted array of
16-byte entries (name hash, then the model's settings) at title+`999F450`, its count at +`999F458`. That
is why every prop name tried before was refused. The list holds three, read with the console's
`marker models` (the names behind the hashes are not known):

| Hash | What it draws (red unless said) |
|---|---|
| `0C5B4035` | The race chevron. Unturned it lies flat pointing north; 90 about x stands it up pointing up; z turns it like a heading. |
| `94FDAE17` | A cylinder with a ring on the ground. |
| `EC032ADD` | A cylinder in the objective pink. Races stand one at each saved race's start. |

`color_objective` drew nothing on the chevron; the colours the title knows are not listed yet. Kinds [1],
[3] and [5] are made, but draw nothing (with their vectors at the marker or near it): script volumes,
it seems. `_MODIFY_MARKER` (`F328ABEBE20D5E19`) exists; a moved checkpoint is remade
instead.

## On the client

In the lobby, where the host has `race.lobby`, a box at the top right under the game's money, in the
look VISE's UI kit took from the game (a dark box with a pink bar on its left): the race's name, "Racers:
2", "Waiting for racers to join", and "Starts in 0:40" over a pink meter filling to the start (no meter
from a server that sends no time). The game's tip is not used for it: it shows one line only, and
sounds each time it is posted. Elsewhere a text panel at the top right (the race, the racers). From the count to the finish it draws the race in the look of the game's race HUD, at the bottom right
([`race.hud`](../../mods/sixm/src/ui/race_hud.rs)): PROGRESS with its share in a slanted box, the place
among the racers ("2 / 6") in a chequered box edged in pink, and the clock, which the host runs on by
itself between the script's updates (five a second). Progress is the checkpoints passed and the way to
the next along the straight lines between them, so it reads 0% until the first is passed if the racer
strays farther from it than that leg is long. The type is Bahnschrift, Windows' own DIN face, at its
boldest and narrowest, read from the system's fonts folder; nothing is shipped, and without it egui's
own face is used. A host without `race.hud` gets the text panel throughout. In the game: drawn through a
count and a run, the clock and progress moving, and gone at the end. The
count, GO and the racer's own finish are the game's big message in the middle (`ui.game_notice("big")`:
"3", "2", "1", then "GO!" over the race's name; "1st" over the time); being joined is a tip on the left,
and others finishing, being put back and the race ending are toasts on the right. Each checkpoint passed
(not the finish) is a short tip ("Checkpoint 2 / 5"), for the game's own sound, there being no native
for the sound alone. A host without
`ui.game_notice`, or a game build whose notice functions do not match, gets sixm's own notices with the
same words. [The host](../../mods/sixm/src/game_notice.rs) builds each notice the way the title does
(VISE's recipe, see the [attribution](attribution.md)) and posts it on the game's thread under the
natives' lock; a new one from the same resource and of the same kind takes the last one's place
(`_CLEAR_MESSAGE_REQUEST`). In the game: all five kinds drew from the `notice` command, and a race showed
3, 2, GO! and "The race was called off." in the game's own. The markers are the game's: the script hands the host up to 20 marks
(`race.marks`: the next checkpoint, every one after it, the grid spot) and
[the host](../../mods/sixm/src/race.rs) makes and removes them. Only the next checkpoint (the finish, once
it is next) is one of the game's race checkpoints, so only it stands as a beam; the ones after it and the
grid spot are blips labelled by the script ("Checkpoint 3", "Finish"). The game draws a beam for every
race checkpoint it makes, so a host without `race.seat` (which drew the one after as a race checkpoint
too) is sent only the next one and the one after. A build without the marker natives gets labelled blips
for all of them. Scripts get no handles; only the `race` resource has the bindings; its marks, seat,
hold and ghosts go when it stops.

A track's points are where a player stood or drove, about a metre up, so a beam made there floated. The
host looks for the ground under each beam (`GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD`, from a metre above
the point, accepted only up to 5 m below it) twice a second until it finds it, and makes the beam there
(the game's race checkpoints cannot be moved, so it is made again). Ground not loaded yet (the game
reads 0 or nothing) leaves the beam where it was given until it is.

The ghosts are this game's alone: each frame `SET_ENTITY_NO_COLLISION_ENTITY` both ways between the
race's car (or the car the player is in) and every other shared car here, which in the race's own part
of the world are the racers'. The native keeps a list of pairs on the first car, each with a mode (twice
the last argument, see [contacts](../vehicle-engine/04-contacts.md)). With false the pair passes through
until it is changed; to let it go the host asks for the pair again with true, and from then the cars hit
each other again. Asked with true alone, they hit each other from the start. Each racer's game does the
same for their own car, so a pair passes through on both sides. The `blips` report gives the closest
another shared car came to ours since the ghosts were let go: about 2 m or more when they hit each
other, near nothing when one passes through. The host
also sets `SET_ENTITY_ALPHA` 140 on the ghosts (and `RESET_ENTITY_ALPHA` when they turn solid); the game
keeps the value (`GET_ENTITY_ALPHA` reads 140) but draws the cars solid all the same. Taking a car's
whole collision away instead (`SET_ENTITY_COLLISION` false, physics kept) is not a way: a car so treated
turned over onto the next one.

## Compatibility

Nothing in the protocol changes. Races travel as resource events over the reliable channel that every
client and server since resources have carried, under the usual event limits. The car's place rides in
the spawn message every build already reads.

| Server | Client | Result |
|---|---|---|
| Without the resource | Any | No races. Nothing else changes. |
| With it | Older than key points | `/race cp` only: the client ignores `race:draft` and sends no `race:cp`. |
| With it | Without `race.respawn` | No resets: a racer who gets out is put back in the car where it is. `race:back` is ignored, so the server's checks only refuse claims. |
| Older than the car in player records | Any | No car checks: `p.car` is nil, so `driving` counts as yes. The jump check still runs. |
| With it | Not saying which shared car it is in | The car checks never start for that racer (they are never seen in their car); the jump check still runs. |
| With it | With `race.hold` | Full races: one beam on the ground, every checkpoint on the map, seated on the grid and kept in the car, held until GO, ghosts at the start, no traffic. |
| With it | With `race.seat` | Full races as above, but the car can jump the start, the racer can get out, the engine is theirs to start, the ghosts are never let go, beams float and the game's own vehicles stay. |
| With it | With `race.world` and start marks | Races with the next two checkpoints as beams, cars made on their grid spots without ghosts, and the racer gets in themselves. |
| With it | With four-mark `race.marks` only | Races with checkpoint markers but no start blips (the script falls back to the race's own four marks); the time, weather and traffic are the server's. A start is found with `/race list` and its place. |
| With it | Older | The script runs; no map markers. It still races, with the distance in the panel. |
| With it | Without `race.organizers` | No organizers: E at the start line opens the race. The extra fields in `race:starts` are ignored. |
| Older than organizers | With `race.organizers` | No `organizer` in the starts: nobody stands anywhere, and E at the start line opens the race as before. |
| With it | With `race.organizers` but no `organizer` mark | The organizer mark is refused once; from then on each start has its blip and cylinder as before. |
| With it | Without `race.organizer_states` | Organizers are taken to work once the host stands them; E at the start line only where it can't. |
| With it | Without `race.ghost_only` | Ghosts as before: every shared car here, not only the race's. |
| With it | Without `race.organizer_prompt` | The game's prompt to focus on the organizer, then "Browse races", as before. |
| With it | Without `race.menu` or `race.prompt` | The organizer is talked to through sixm's panel: E near them, Up/Down to choose. |
| With it | Without `ui.game_notice` | The count and the rest in sixm's own notices. |
| With it | Without `race.hud` (or not drawing with egui) | The text panel through the race: time, checkpoints, the distance to the next one, the standings. |

## What is checked, and what is not

The tests cover a race from lobby to results, refused claims (too early, too far, out of order), the
grid, zone changes, the host leaving, saved tracks, the client's countdown with its latency allowance,
its claims and markers, and an older client; and the host's handling of markers (moving them on,
remaking a dropped one, the limit).

Checked in the game (one client on a local server, build 188, a start line and four checkpoints at the
airport): the race blips are made (`blips` in the F9 console: race marks live 2, none failed). They show
on the pause map as pink dots, labelled "Checkpoint 1" with the distance when pointed at. They draw no
GPS line by themselves. The panel, the count of 4, 3, 2, 1 and GO, the server's "Go!", accepted
checkpoints, the finish ("finished 1st in 1:01.3") and the results all worked, and the blips were gone
after it ended. The client was moved between checkpoints by teleport, not driven.

The race checkpoint was then checked on its own with the console's `marker` command: the beam stands
where it is put, with its distance, its map blip reads "Checkpoint" (or "Finish Line"), and with +19 at
0 the game took it away when the player walked in. Then a race (start line, two checkpoints, finish)
ran with them: the beam stood at checkpoint 1 through the countdown; once through it, the map showed
checkpoint 2 and the finish as "Checkpoint", then the finish flag; the finish was announced
("finished 1st in 1:26.3") and no checkpoint was left on the map. The finish beam itself was not on
screen (the camera can't be turned from automation).

Saved races were then checked in the game (one client, local server, an admin key): `/race new`, `cp`,
`time 21:30`, `weather rain` and `save` put the start on the map and minimap; at it the panel read
"Press E to start it"; E opened the race and the chat said so with the 60 seconds; the racer went to
the race's zone (`0x52430001` in the server log) and to the side of their grid spot, where the race's
tulip stood; the game went to 9:30 pm and rain at once; the reminder and the count came by themselves;
the racer drove (not teleported) through the checkpoint beams and finished, the results went to the
chat, and the racer was back in zone 0 with the server's time and weather.

Seen there and not as designed: the checkpoint after the next one also stood as a beam (the +1A byte
alone does not keep it to the map), so now only the next one is a race checkpoint; and a car its racer
is still sitting in when the race ends stops being shared but stays in that racer's own game until they
get out. A resource restart sends the starts
before the clients' scripts are back, so the client asks for them (`race:ask`) when it starts.

One beam, seating and ghosts were then checked in the game the same way, with a third checkpoint added
by `/race edit`: one beam stood at the next checkpoint and the other two were dots on the minimap; the
racer was put in the driver's seat as the car came (from on foot, and from another car); a shared car
made in front of the race's car (chat `/car`) did not push it away, and after GO the race's car drove
through it; past 10 s, apart, the ghost was let go (`blips`: `ghost false | ghosts 0`). A car left on
the grid spot (a racer's own, kept from an earlier race) stopped the race's car being made there
(`carspawn_blocked`), and the racer was not seated.

That build never let the ghosts go: a car passed through the race's car long after 10 s. The next
build was checked against the same list. On joining, the host cleared 71 of the game's vehicles within
a few seconds (population type 6: parked cars, the planes, a car left from an earlier race), then one
or two a second as the game made more. The car came and the player was in it with the engine running at
once; held, the throttle did not move it; F began to get out and the player was put straight back.
After GO the race's car drove through a shared car on the grid, and the hold and the ghost were let go
(`held false | ghost false | ghosts 0`). With ghosting turned on and off from the console, a shared car
let go of stopped the race's car at its bumper and was pushed, twice (closest since let go 3.2 m, from
before they parted). The beam was found 1.3 m above the ground, remade on it, and stood on the tarmac.

Resets and the server's checks were then checked in the game the same way (a start line and two
checkpoints on the Gellhorn track). After GO, F got the player out and the host put them straight back
on the grid in the race's car, repaired (`race: put back at -6787,2134,18, repaired`). A 500 m teleport
from the console carried the car up the track; the server sent the racer back within the quarter
second ("… sent back: moved 506 m in 0.3 s." in its log), the client reset at once, and the car stood on its
wheels on the grid. Joining a race from a car left the start no longer cleared that car with the
traffic (it had cleared a player's own Thrax, population type 6, the same as some traffic).

Also not checked: a wrecked car and its replacement (only the tests), the out-of-car send-back (the
client puts a racer back before the 3 s run out, so only the tests), two clients in one race, the
countdown across real latency, the minimap (it was not on screen), and whether 60 m of slack suits fast
cars.

## Cars out of place in a full race (2026-12-14)

A session on the public server with about 90 players had races of five to seven where the other cars
were badly out of place. The client's log of one of them (four minutes, seven racers) showed the first
of four causes; the other three are from reading the code with it, and none of the four has been
measured in a race since. All were changed that day:

1. **Street life shared into the race.** One racer's game shared 131 cars and 32 people into the race's
   zone in those four minutes, another 130 cars, and 1,961 shared things were taken away again, up to
   29 new ones a second. Each was made and deleted in every other racer's game, and the server sends
   states of the nearest 40 things each time and of the rest half as often: with that many parked cars
   and people nearer than the car ahead, the race cars were the rest. A race's zone now has no street
   life (step 3 above), and the server puts kept cars (a player's, a script's) before a game's own
   people and parked cars when it orders what is near a player.
2. **Fifteen states a second, not twenty.** A car's next state was due 50 ms after the last was sent, so
   a frame late each time: every fourth frame at 60 frames a second. It is now due 50 ms after the last
   was due (`objects::sent_at`), as a player's own states are.
3. **Half and a third of those farther off.** The server sent a car's states each time within 60 m,
   every other to 150 m and every third beyond: 7.5 and 5 a second of 15, for cars that are mostly
   60 m and more apart in a race and cover 5 m between two states at 50 m/s. With no more than 16 kept
   cars near a player, theirs now come each time to 150 m and every other beyond. And where states are
   thinned it is by turns as well as by time, so a game's frames or a bunched network do not cost a
   far car another turn.
4. **A copy left behind stayed behind.** A copy more than 12 m from its owner's car for a second was
   put there only if a player of this game rode in it. A watched car's copy that hit something its
   owner missed (or whose owner was put back at a checkpoint) drove after it at a few metres a second.
   A watched car its owner drives is now put on its owner's place too, where no car and no one is in
   the way.

Checked by test: the zone switch end to end between two clients, the order and the turns of the feed,
the twenty states a second at 24 to 144 frames, and the race script turning the switch off and on. On
a local server a script moved two headless clients to a zone, one of them sharing 12 people as a
game's population: turned off, the server took the 12 away and refused the 231 it asked to share in the next 35 s; turned on
again, they were shared as before. Not checked in the game: a race of several real clients, which is
where this showed, nor the copy put back on its owner's place.

Also seen in that log: a racer's game sent its flight recorder (450 lines, for a `seat_stuck`) 19 s into
the race, all at once, and the server answered "you are sending too much: wait a moment": it takes 60
messages at once and 20 a second, so it kept about 60 of the lines, and anything else that game sent in
that moment (a checkpoint claim) went the same way. A report's lines now go ten a second. They stay with the connection the report was asked on: what is left when the game leaves that server, or joins another, is dropped and none of it goes to the new one. `report` says when one is not taken (one still going, or one started in the last 30 s) instead of "sending".

What the checks cannot do: every position comes from the racer's own game, so a client changed to lie
(moving in steps under the speed limit, or claiming a car it is not in) is not caught. They catch the
usual cheats: a menu's teleport, a swapped or spawned car, and a checkpoint reached out of the car.

## Cars far off standing still (2026-12-14, the evening after)

With the changes above on the public server and in the client, a race of ten was a bit better and not
good. What follows is from that client's flight recorder (`%LOCALAPPDATA%\larp\logs\sixm-flight.txt`,
copied every 45 s while the game ran: about 70 s out of the last 100 s of a 3:22 race, cars at 40 to 80 m/s) and its
log. It is one game's view, the leader's, so most cars were behind it and far off.

What the first changes did, as read there:

- A race's world is quiet. In the 10 s before the move into it this game counted 854 shared objects
  come and 701 go; in the race it was 1 and 0, or 3 and 0, each 10 s.
- A race's cars come each time to 150 m (55 to 63 ms between states) and every other beyond (about
  112 ms).

What was still wrong:

1. **A copy far off stood still and was put in place every two or three seconds.** One sample a player
   every 250 ms, the owner faster than 5 m/s:

   | from us   | samples | off, median | off, worst tenth | copy standing |
   |-----------|---------|-------------|------------------|---------------|
   | 0-30 m    | 17      | 2.4 m       | 20.6 m           | 0%            |
   | 30-60 m   | 41      | 2.5 m       | 6.8 m            | 0%            |
   | 60-100 m  | 9       | 3.6 m       | 5.2 m            | 0%            |
   | 100-150 m | 64      | 1.9 m       | 4.2 m            | 0%            |
   | past 150 m| 645     | 18.2 m      | 102.6 m          | 59%           |

   The 5 s vehicle traces say the same: a car 149 to 217 m off with its ground asked for
   (`load_collision=1`) was 0.7 to 2.1 m out at the median, and the same cars 230 to 440 m off were 37
   to 88 m out, 100 to 200 m at the worst twentieth. In those 70 s there were 21 `frozen_far` and 9
   `desync` placements. The game does not move a car where it has no ground loaded, and asking for the
   ground (far_cars.rs) carries only so far at these speeds. Watched on foot after an earlier race, a
   copy also stood for 1.4 to 2.1 s after each placement, 85 and 130 m off, with its velocity written
   every tick: a car that was put somewhere is held for a while too.

   The 20 m in the nearest row is one car that came past from 230 to 360 m behind: it arrived still out
   of place.

2. **A racer some 450 m off was taken away and made again**, a new ped and a new car each time: one
   three times in two seconds. Shown and taken away had the one distance.

Changed in the client:

- **A copy the game does not move is carried** (`carry_next` in puppets.rs). A car a player drives and
  we only watch, 60 m or more from us, that stands a quarter of a second while its owner drives, is put
  on its owner's place, rotation and velocity every tick, so it moves as its owner does. It is let go
  when the game's velocity for it reads as moving again (asked once a second by a tick without a
  placement), within 30 m of us, or when its owner stops; one that stands again within a second and a
  half of being let go is carried 3 s whatever its velocity reads. Never onto another car or someone.
  `ev=vehicle_carry` and `ev=vehicle_carry_end` (with how long, and what the velocity read) say when.
- **One that is shown is kept to 520 m** (`SHOWN_KEEP`), and made as before within 450 m.

Checked: the rule by its tests, and a run of ticks where the game moves nothing (the copy is never more
than two ticks' travel behind), and then a race.

### A race on that build

A race of seven on the public server the same evening (3:32, the flight recorder for 140 s of it, this
game second), the same measure, beside the race before:

| from us    | before: median | worst tenth | over 10 m | carried: median | worst tenth | over 10 m |
|------------|----------------|-------------|-----------|-----------------|-------------|-----------|
| 0-60 m     | 2.5 m          | 14.6 m      | 10%       | 1.4 m           | 3.0 m       | 1%        |
| 60-150 m   | 2.0 m          | 4.3 m       | 6%        | 1.9 m           | 3.2 m       | 2%        |
| 150-250 m  | 2.2 m          | 49.0 m      | 17%       | 2.1 m           | 3.7 m       | 2%        |
| 250-400 m  | 42.5 m         | 102.8 m     | 76%       | 2.1 m           | 5.0 m       | 8%        |
| past 400 m | 4.3 m          | 108.4 m     | 45%       | 23.6 m          | 286.9 m     | 55%       |

No `frozen_far` placement and 6 `desync` ones in those 140 s (21 and 9 in 70 s before), and 18 carries.
The 5 s traces of watched cars: 1.0 to 1.6 m out at the median and 2.4 to 3.1 m at the worst twentieth,
at every distance to 400 m.

The game does not take a carried car back. Of 38 carries that evening 3 ended with the game moving the
car, 2 within 30 m of us, 7 with the owner stopped; the others ended 400 m off, where the car's states
stop. They lasted 6 s at the median and 28 s at the longest: a car far off is carried for as long as it
is far off, which is what was allowed for.

### Past 400 m

The last row got worse, and by the second change. The server sends a car's states to those within
400 m of it (`RELEVANT`), and past that only its driver's own state, once a second (`FAR_EVERY`). So:

- A copy kept to 520 m had nothing to go by from 400 m on and stood on the road where it was last
  heard. One racer stayed 400 to 520 m ahead for nine seconds; their car stood 350 m behind them, we
  drove up to it, and at 48 m it was put on its owner, 381 m off.
- The racers were still made and taken away, one a second: a ped asked for, shown 0.2 s later and
  taken away 6 ms after that. Kept to 520 m was not the cure, since a player in this loop was made at
  the same distance they were taken away at, whatever it was. And the distance itself saws: to where a
  racer *was*, heard once a second, it falls by our own speed for a second and jumps back.

Changed:

- **A car past the server's reach goes by its driver's own state** (`far_place` in objects.rs,
  `place_far` in puppets.rs). That state has the car's place, turn and velocity. A copy not heard for
  600 ms whose driver's state is newer, no older than a second and a half, and 300 m or more from us is
  put on it, moved on by its age, every tick. `ev=vehicle_far_move` and `ev=vehicle_far_move_end`.
- **Far is judged by where a player is by now** (`by_now`: the state moved on by its age), for players
  and for their cars, and a player is made within 450 m and kept to 520 m (`past_shown`).

Checked by their tests. Not checked in the game: between its driver's states a far car goes straight on
for a second, so on a bend it will step sideways once a second, 400 m and more away.

Not looked at: a car within 150 m is 1.4 to 2 m out at the median at these speeds (about 30 ms of
travel), which is the playback itself.

## Next

1. In the game: two clients, driving rather than teleporting, to see the count line up and the standings
   change places.
2. A dimmer look for the one after (the +1C float, the optional floats), what the trigger does when
   left on (a sound or flash on passing), and a blip route.
3. Take the car from under a seated racer at the end (a car left on the grid spot stops the next race's
   car until the traffic clearing takes it), a see-through look for ghosts, and laps.
4. Stop the exit itself rather than putting the racer back (the game's control numbers are not known
   yet).
