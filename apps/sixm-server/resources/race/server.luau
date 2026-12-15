-- Car races. Admins define a race once (the track, the car, the time and the
-- weather) and it is saved. Every player sees each saved race's start on the
-- map; whoever goes there can open it, the chat tells everyone, and those who
-- join race in their own copy of the world (no one else, no traffic) in the
-- race's car, time and weather.
--
-- The server owns every race: the track, who is in it, when it starts, which
-- checkpoints each racer has passed, the standings and the finish order.
-- Clients only draw it and say "I reached checkpoint N"; the server checks
-- that against the position it already has for them, and that they drive the
-- race's car. It also watches every racer while the race runs: one who moves
-- faster than a car can (a teleport), or stays out of the race's car (got
-- out, or in another), is sent back to their last checkpoint.
--
-- Point 1 of a track is the start line (the grid forms behind it, facing
-- point 2); points 2..n are the checkpoints, the last one the finish.

local RADIUS = 12          -- metres around a checkpoint, across the ground
local HEIGHT = 15          -- and up or down
local SLACK = 60           -- the server's copy of a position trails the car
local GAP = 20             -- the least distance between two points
local MAX_POINTS = 64
local MAX_RACERS = 16
local MAX_RACES = 16       -- saved races (each start is a map marker)
local COUNTDOWN = 5        -- seconds of count once the race starts
local JOIN_WAIT = 60       -- seconds others get to join an opened race
local REMIND_AT = 15       -- seconds before the start when the chat says it again
local START_REACH = 10     -- metres from the start line where a race can be opened
local CAR_REACH = 150      -- a racer's car comes once they are this close to their grid spot
                           -- (the world there is loaded in their game), or say they are there
local READY_WAIT = 20      -- seconds the start waits, past the lobby, for racers still getting in
local NEAR_PLACE = 25      -- metres within which every server program places a script's car
local GRID_BACK = 6       -- metres behind the start line the first row is
local GRID_ROW = 8        -- metres between rows of the grid
local GRID_SIDE = 2.5     -- metres either side of the middle each column is
local FINISH_GRACE = 120   -- seconds the others get once the winner is in
local RUN_LIMIT = 1800     -- a running race ends after this many seconds
local ZONE_BASE = 0x52430000 -- racers' own copy of the world: this plus the race's serial
local TOP_SPEED = 130      -- metres a second no race car reaches: faster is a teleport
local JUMP_SLACK = 40      -- metres on top, for positions that arrive late or bunched
local BACK_REACH = 30      -- metres from the grid or a passed checkpoint where a reset may land
local OUT_OF_CAR = 3       -- seconds out of the race's car (or in another) before being sent back
local BACK_GRACE = 3       -- seconds after being sent back before the checks look again
local NEW_CAR_WAIT = 5     -- least seconds between new cars for a wrecked one
local NAME = "^[%w_%-]+$"
local CARS = {tulip = "3d45e1e69ec09232"}
local DEFAULT_CAR = CARS.tulip
local WEATHERS = {"sunny", "clear", "clouds", "overcast", "fog", "drizzle", "rain", "thunder", "hurricane"}

local race = nil           -- the race being run, if any (one at a time)
local serial = 0
local drafts = {}          -- admin id -> the race they are defining
local homes = {}           -- racer id -> {zone, key, race}: where they go back to
local lost = {}            -- player key -> home, only if still in that race zone

local function tell(id, text)
    if id == 0 then print(text) else notice(id, text) end
end

-- A line in everyone's chat.
local function shout(text)
    net.emit(-1, "chat:add", {kind = "system", text = text})
end

local function valid(n)
    return type(n) == "number" and n == n and math.abs(n) < 100000
end

local function flat(a, b)
    local dx, dy = a.x - b.x, a.y - b.y
    return math.sqrt(dx * dx + dy * dy)
end

local function clean(name)
    local s = tostring(name or ""):sub(1, 24):gsub("[^%w _%-]", "?")
    return s
end

local function clock(ms)
    local t = math.max(0, math.floor(ms / 100))
    return string.format("%d:%02d.%d", t // 600, (t // 10) % 60, t % 10)
end

local function ordinal(n)
    local tail = if n % 100 >= 11 and n % 100 <= 13 then "th"
        else ({"st", "nd", "rd"})[n % 10] or "th"
    return tostring(n) .. tail
end

local function known_weather(w)
    for _, name in WEATHERS do
        if name == w then return true end
    end
    return false
end

-- Ready to race here: in the game, in the given part of the world, with a
-- known position.
local function present(p, zone)
    return p and p.pos and valid(p.pos.x) and valid(p.pos.y) and valid(p.pos.z) and (zone == nil or p.zone == zone)
end

---------------------------------------------------------------------------
-- Saved races

-- A saved race as stored, checked; nil if damaged. Tracks saved by the
-- first version (a bare list of points) take the default car and weather.
local function definition(saved)
    if type(saved) ~= "table" then return nil end
    local list = if saved.points ~= nil then saved.points else saved
    if type(list) ~= "table" or #list < 2 or #list > MAX_POINTS then return nil end
    local points = {}
    for i, p in list do
        if type(p) ~= "table" or not (valid(p[1]) and valid(p[2]) and valid(p[3])) then return nil end
        points[i] = {x = p[1], y = p[2], z = p[3]}
    end
    local car = if type(saved.car) == "string" and saved.car:match("^%x+$") and #saved.car <= 16 then saved.car else DEFAULT_CAR
    local hour = if type(saved.hour) == "number" and saved.hour >= 0 and saved.hour <= 23 then saved.hour // 1 else 12
    local minute = if type(saved.minute) == "number" and saved.minute >= 0 and saved.minute <= 59 then saved.minute // 1 else 0
    local weather = if type(saved.weather) == "string" and known_weather(saved.weather) then saved.weather else "clear"
    -- Where its organizer stands, if an admin placed one (else beside the start).
    local o = saved.organizer
    local organizer = if type(o) == "table" and valid(o[1]) and valid(o[2]) and valid(o[3])
        then {x = o[1], y = o[2], z = o[3]} else nil
    -- Ghost races: the racers' cars pass through each other the whole way.
    return {points = points, car = car, hour = hour, minute = minute, weather = weather, ghost = saved.ghost == true,
        organizer = organizer}
end

local function stored(def)
    local pts = {}
    for i, p in def.points do pts[i] = {p.x, p.y, p.z} end
    return {points = pts, car = def.car, hour = def.hour, minute = def.minute, weather = def.weather,
        ghost = if def.ghost then true else nil,
        organizer = if def.organizer then {def.organizer.x, def.organizer.y, def.organizer.z} else nil}
end

-- How far beside the start line its organizer stands, if not placed.
local ORGANIZER_ASIDE = 6

-- Where a race's organizer stands, facing its start line: where an admin
-- placed them, else to the right of the start line as the race sets off.
-- Heading in degrees, 0 north, counter-clockwise (the game's).
local function organizer_spot(def)
    local start, second = def.points[1], def.points[2]
    local at = def.organizer
    if not at then
        local dx, dy = second.x - start.x, second.y - start.y
        local len = math.sqrt(dx * dx + dy * dy)
        if len < 0.01 then dx, dy, len = 0, 1, 1 end
        at = {x = start.x + dy / len * ORGANIZER_ASIDE, y = start.y - dx / len * ORGANIZER_ASIDE, z = start.z}
    end
    local fx, fy = start.x - at.x, start.y - at.y
    local heading = if fx * fx + fy * fy < 0.01 then 0 else math.deg(math.atan2(-fx, fy)) % 360
    return {x = at.x, y = at.y, z = at.z, heading = heading}
end

-- A car's name where it has one, else its model hash.
local function car_name(car)
    for name, model in CARS do
        if model == car then return name end
    end
    return car
end

-- What is stored under `key`; nothing if it isn't a list of races.
local function kept(key)
    local all = store.get(key)
    return if type(all) == "table" then all else {}
end

-- The races that come with the server (`races.luau`), by name.
local function bundled()
    return if type(BUNDLED_RACES) == "table" then BUNDLED_RACES else {}
end

-- Every race by name: those that come with the server, then tracks saved
-- before races had settings (`tracks`), then `races`, each over the last. A
-- bundled race deleted on this server is kept in `races` as false.
local function saved_races()
    local out = {}
    for name, saved in bundled() do
        local def = type(name) == "string" and definition(saved)
        if def then out[name] = def end
    end
    for name, saved in kept("tracks") do
        local def = definition(saved)
        if def then out[name] = def end
    end
    for name, saved in kept("races") do
        if saved == false then
            out[name] = nil
        else
            local def = definition(saved)
            if def then out[name] = def end
        end
    end
    return out
end

-- Whether a race was saved on this server (as opposed to one that came with it).
local function own_race(name)
    local r = kept("races")[name]
    if r == false then return false end
    return (r ~= nil and definition(r) ~= nil) or definition(kept("tracks")[name]) ~= nil
end

-- Every race's name: the host's own first, then those that came with the
-- server, each sorted. Only the first MAX_RACES are shown, so one that came
-- with the server never takes the place of one of the host's own.
local function race_names()
    local own, given = {}, {}
    for name in saved_races() do table.insert(if own_race(name) then own else given, name) end
    table.sort(own)
    table.sort(given)
    for _, name in given do table.insert(own, name) end
    return own
end

-- The races players can see and open: the first MAX_RACES of `race_names`,
-- the ones on the map. By name, to true.
local function shown_names()
    local names, shown = {}, {}
    for _, name in race_names() do
        if #names >= MAX_RACES then break end
        table.insert(names, name)
        shown[name] = true
    end
    return names, shown
end

-- Each saved race's start line, for the map, to one player or everyone.
-- Racers can join only until the lobby closes: once the start waits for
-- those still getting into their cars, a newcomer would not load in time.
local function joinable(r)
    return r ~= nil and r.state == "lobby" and not r.waitUntil
end

local function send_starts(to)
    local list = {}
    local all = saved_races()
    for _, name in shown_names() do
        local def = all[name]
        local p = def.points[1]
        -- The start line, then where its organizer stands and what to show
        -- of it there (clients from before organizers read only the first).
        table.insert(list, {name = name, x = p.x, y = p.y, z = p.z, organizer = organizer_spot(def),
            checkpoints = #def.points - 1, car = car_name(def.car), ghost = def.ghost,
            time = string.format("%02d:%02d", def.hour, def.minute), weather = def.weather})
    end
    net.emit(to, "race:starts", list, if joinable(race) then race.name else false)
end

---------------------------------------------------------------------------
-- The race being run

local function members()
    local out = {}
    if race then
        for _, id in race.order do
            if race.racers[id] then table.insert(out, id) end
        end
    end
    return out
end

local function announce(text)
    for _, id in members() do notice(id, text) end
end

-- Where racer `slot` (1-based; nil is 1) lines up: two columns behind the
-- start line, facing the first checkpoint, each car on a spot of its own.
-- A game makes no shared car where another vehicle stands, so cars made on
-- one spot all wait but the first. Heading in degrees, the game's way (0
-- faces +y, 90 faces -x).
local function grid(points, slot)
    local a, b = points[1], points[2]
    if not a then return nil end
    local dx, dy = 0, 1
    if b then
        local len = flat(a, b)
        if len > 0.001 then dx, dy = (b.x - a.x) / len, (b.y - a.y) / len end
    end
    local heading = math.deg(math.atan2(-dx, dy)) % 360
    local i = math.max(1, math.floor(slot or 1)) - 1
    local back = GRID_BACK + GRID_ROW * (i // 2)
    -- Odd slots on the left of the way the track goes, even on the right.
    local side = if i % 2 == 0 then -GRID_SIDE else GRID_SIDE
    local rx, ry = dy, -dx
    return {x = a.x - dx * back + rx * side, y = a.y - dy * back + ry * side, z = a.z, heading = heading}
end

-- The lowest grid slot no racer in the race has: a racer keeps theirs, so a
-- car made never has to move.
local function free_slot(r)
    local taken = {}
    for _, me in r.racers do
        if me.slot then taken[me.slot] = true end
    end
    local slot = 1
    while taken[slot] do slot += 1 end
    return slot
end

-- Where a racer goes back to: the last checkpoint they passed, facing the
-- next; before the first, the grid. Points 2.. are the checkpoints.
local function back_point(r, me)
    local next = me.next
    if next <= 2 then return grid(r.points, me.slot) end
    local a, b = r.points[next - 1], r.points[next]
    if not a then return grid(r.points, me.slot) end
    local dx, dy = 0, 1
    if b and flat(a, b) > 0.001 then dx, dy = (b.x - a.x) / flat(a, b), (b.y - a.y) / flat(a, b) end
    return {x = a.x, y = a.y, z = a.z, heading = math.deg(math.atan2(-dx, dy)) % 360}
end

-- Whether `pos` is somewhere a racer may be put back to: the grid or a
-- checkpoint already passed. Going back is never a gain.
local function passed_place(r, me, pos)
    local g = grid(r.points, me.slot)
    if g and flat(pos, g) <= BACK_REACH then return true end
    for i = 2, me.next - 1 do
        if r.points[i] and flat(pos, r.points[i]) <= BACK_REACH then return true end
    end
    return false
end

-- Whether a racer drives the race's car. Unknown counts as yes: a server
-- that does not say which car a player is in, or a racer not yet seen in
-- theirs (a game too old to say which car it is in never is).
local function driving(p, me)
    if p.car == nil then return true end
    local yes = p.car ~= false and p.car.object == me.car and p.car.driver == true
    if yes then me.drove = me.car end
    return yes or me.drove ~= me.car
end

local function send_track(id)
    local r = race
    local pts = {}
    for i, p in r.points do pts[i] = {p.x, p.y, p.z} end
    local g = r.racers[id] and grid(r.points, r.racers[id].slot)
    net.emit(id, "race:track", r.serial, pts, RADIUS, if g then {g.x, g.y, g.z} else false, r.name,
        {hour = r.def.hour, minute = r.def.minute, weather = r.def.weather, traffic = false, ghost = r.def.ghost == true})
    local me = r.racers[id]
    if me and me.car then net.emit(id, "race:car", r.serial, me.car) end
end

-- Finished racers by place, then whoever has passed the most checkpoints,
-- then whoever is closest to their next one.
local function standings()
    local r = race
    local list = {}
    for _, id in members() do
        local me = r.racers[id]
        local p = player(id)
        local left = math.huge
        local target = r.points[me.next]
        if target and p and p.pos and valid(p.pos.x) and valid(p.pos.y) then left = flat(p.pos, target) end
        table.insert(list, {racer = me, left = left})
    end
    table.sort(list, function(a, b)
        local x, y = a.racer, b.racer
        if x.done ~= y.done then return x.done end
        if x.done then return x.place < y.place end
        if x.next ~= y.next then return x.next > y.next end
        if a.left ~= b.left then return a.left < b.left end
        return x.id < y.id
    end)
    local rows = {}
    for i, e in list do
        local me = e.racer
        rows[i] = {id = me.id, name = clean(me.name), place = i, cp = math.max(0, me.next - 2),
            done = me.done, ms = me.ms or false}
    end
    return rows
end

-- The standings, and in the lobby the seconds until it closes (last, so
-- clients from before it read the rest as ever).
local function send_standings()
    if not race then return end
    local rows = standings()
    local closes = if race.state == "lobby" then math.max(0, race.closesAt - now()) else false
    for _, id in members() do net.emit(id, "race:standings", race.serial, race.state, rows, closes) end
end

-- A racer back where they were: their car gone, the rest of the world back.
local function send_home(id)
    local home = homes[id]
    homes[id] = nil
    if not home then return end
    local p = player(id)
    if not p then
        lost[home.key] = home
    elseif p.key == home.key then
        remove_held_car(id)
        -- A script or an admin may have already moved the player elsewhere.
        if p.zone == home.race then set_zone(id, home.zone) end
    end
end

-- Whether the games in a race's world share their own people, traffic and
-- parked cars with each other. A race has no traffic, so its racers' games
-- share none: with it, every racer's street life was copied onto the track
-- of every other (hundreds of cars a race), which cost the race cars their
-- share of updates. A server before 2026-12-14 has no such switch.
local function zone_ambient(zone, on)
    if set_zone_ambient then set_zone_ambient(zone, on) end
end

local function finish_race(reason)
    local r = race
    if not r then return end
    if r.state == "running" or r.state == "done" then
        local rows = standings()
        local lines = {}
        for _, row in rows do
            table.insert(lines, if row.done then string.format("%s %s %s", ordinal(row.place), row.name, clock(row.ms))
                else string.format("DNF %s", row.name))
        end
        if #lines > 0 then shout(string.format("%s race results: %s", r.name, table.concat(lines, ", "))) end
        for _, id in members() do net.emit(id, "race:standings", r.serial, "done", rows) end
    end
    for _, id in members() do
        net.emit(id, "race:end", r.serial, reason)
        send_home(id)
    end
    zone_ambient(r.zone, true)
    race = nil
    send_starts(-1)
end

local function remove_racer(id, why)
    local r = race
    if not r or not r.racers[id] then return end
    r.racers[id] = nil
    local index = table.find(r.order, id)
    if index then table.remove(r.order, index) end
    if player(id) then net.emit(id, "race:end", r.serial, why) end
    send_home(id)
    if #members() == 0 then return finish_race("Everyone left.") end
    if r.state == "running" then
        local open = false
        for _, other in members() do
            if not r.racers[other].done then open = true end
        end
        if not open then finish_race("Everyone has finished.") end
    end
end

local function add_racer(id)
    local r = race
    local p = player(id)
    -- A scene can finish during the race, and a previous grid is never a home.
    local home = p.zone
    if home == 1000 + id then home = 1
    elseif home > ZONE_BASE and home <= ZONE_BASE + serial then home = 0 end
    homes[id] = {zone = home, key = p.key, race = r.zone}
    r.racers[id] = {id = id, name = p.name, next = 2, done = false, slot = free_slot(r)}
    table.insert(r.order, id)
    set_zone(id, r.zone)
    send_track(id)
end

local function join(src)
    local r = race
    if not r then return tell(src, "No race is open. Go to a race's start on the map to open one.") end
    if r.racers[src] then return tell(src, "You are already in this race.") end
    if r.state ~= "lobby" then return tell(src, "This race has started. Wait for the next one.") end
    if not joinable(r) then return tell(src, "This race is no longer taking racers. Wait for the next one.") end
    if not present(player(src)) then return tell(src, "Be in the world to join a race.") end
    if #members() >= MAX_RACERS then return tell(src, string.format("The race is full (%d racers).", MAX_RACERS)) end
    add_racer(src)
    announce(string.format("%s joined the race.", clean(player(src).name)))
end

local function open(src, name, def)
    local p = player(src)
    serial += 1
    race = {serial = serial, name = name, def = def, points = def.points, zone = ZONE_BASE + serial,
        opener = src, state = "lobby", createdAt = now(), closesAt = now() + JOIN_WAIT,
        racers = {}, order = {}, finished = 0, reminded = false}
    zone_ambient(race.zone, false)
    add_racer(src)
    shout(string.format("%s is starting the %s race! Type /race join in the next %d seconds to take part.",
        clean(p.name), name, JOIN_WAIT))
    send_starts(-1)
end

local function begin_count(r)
    if #r.points < 2 then return finish_race("The track has no checkpoints.") end
    r.state = "countdown"
    r.startAt = now() + COUNTDOWN
    for _, id in members() do net.emit(id, "race:countdown", r.serial, COUNTDOWN * 1000) end
    announce(string.format("The race starts in %d seconds.", COUNTDOWN))
end

local function finish(id)
    local r = race
    local me = r.racers[id]
    r.finished += 1
    me.done, me.place = true, r.finished
    me.ms = math.floor((now() - r.startAt) * 1000 + 0.5)
    if r.finished == 1 then r.firstAt = now() end
    for _, other in members() do net.emit(other, "race:finish", r.serial, id, clean(me.name), me.place, me.ms) end
    announce(string.format("%s finished %s in %s.", clean(me.name), ordinal(me.place), clock(me.ms)))
    for _, other in members() do
        if not r.racers[other].done then return end
    end
    finish_race("Everyone has finished.")
end

-- Sends a racer back to their last checkpoint: their game puts them there,
-- in the race's car, repaired.
local function send_back(r, id, why)
    local me = r.racers[id]
    me.backAt, me.last, me.outSince = now(), nil, nil
    net.emit(id, "race:back", r.serial, me.next)
    notice(id, "Sent back to your last checkpoint: " .. why .. ".")
    print(string.format("%s sent back: %s.", clean(me.name), why))
end

-- Every racer, while the race runs: no teleports, and in the race's car.
local function watch(r, id, t)
    local me = r.racers[id]
    local p = player(id)
    if me.done or not me.car or me.needCar or not present(p, r.zone) then
        me.last = nil
        return
    end
    if me.backAt and t - me.backAt < BACK_GRACE then
        me.last = {pos = p.pos, at = t}
        return
    end
    local last = me.last
    me.last = {pos = p.pos, at = t}
    if last then
        local d, dt = flat(last.pos, p.pos), math.max(t - last.at, 0.25)
        if d > TOP_SPEED * dt + JUMP_SLACK and not passed_place(r, me, p.pos) then
            return send_back(r, id, string.format("moved %d m in %.1f s", math.floor(d), dt))
        end
    end
    if driving(p, me) then
        me.outSince = nil
        return
    end
    me.outSince = me.outSince or t
    if t - me.outSince >= OUT_OF_CAR then
        send_back(r, id, if p.car then "in another car" else "out of the race's car")
    end
end

-- A wrecked racer, put back on foot by their game: a new car where they are,
-- once the server has them there.
local function replace_car(r, id)
    local me = r.racers[id]
    local p = player(id)
    local at = back_point(r, me)
    if not at or not present(p, r.zone) or flat(p.pos, at) > CAR_REACH then return end
    local car = spawn_car(id, r.def.car, {handoff = true, at = {at.x, at.y, at.z}, heading = at.heading})
    if not car then return end
    me.car, me.needCar, me.carAt, me.last, me.outSince = car, nil, now(), nil, nil
    me.backAt = now()
    net.emit(id, "race:car", r.serial, car)
end

-- A racer's car, on their grid spot, once they are near enough that their
-- game has the world there: at once from the organizer of a race close by,
-- else when their game says it has put them there (`race:here`), sooner
-- than their position says so (none is sent while a move lands).
local function bring_car(r, id)
    local me = r.racers[id]
    if me.car or (me.carTried and now() - me.carTried < 1) then return end
    local p = player(id)
    local g = grid(r.points, me.slot)
    if not g or not present(p, r.zone) or (flat(p.pos, g) > CAR_REACH and not me.here) then return end
    me.carTried = now()
    me.car = spawn_car(id, r.def.car, {handoff = true, at = {g.x, g.y, g.z}, heading = g.heading})
    -- Their game puts them in it once it is there.
    if me.car then
        net.emit(id, "race:car", r.serial, me.car)
    elseif not me.toldMove and flat(p.pos, g) > NEAR_PLACE then
        -- A server program from before places a script's car only within
        -- 30 m of the player: their game moves them to the grid at once.
        me.toldMove = true
        net.emit(id, "race:move", r.serial)
    end
end

-- The race's cars (shared object ids) to every racer when they change: the
-- only cars their games make ghosts. Clients from before ignore it.
local function send_cars(r)
    local cars, key = {}, {}
    for _, id in members() do
        local car = r.racers[id].car
        table.insert(key, tostring(id) .. "=" .. tostring(car or ""))
        if car then table.insert(cars, car) end
    end
    local k = table.concat(key, ",")
    if r.carsKey == k then return end
    r.carsKey = k
    for _, id in members() do net.emit(id, "race:cars", r.serial, cars) end
end

-- Whether a racer sits in the race's car: driving it, where the server says
-- which car a player is in; else once it is made.
local function ready(id)
    local me = race.racers[id]
    if not me or not me.car then return false end
    local p = player(id)
    if not p or p.car == nil then return true end
    return p.car ~= false and p.car.object == me.car and p.car.driver == true
end

local function waiting_for(r)
    local n = 0
    for _, id in members() do
        if not ready(id) then n += 1 end
    end
    return n
end

net.on("race:here", function(src, serial)
    local r = race
    if not r or r.serial ~= serial or not r.racers[src] then return end
    r.racers[src].here = true
end)

-- Anyone in the race's world who is not racing in it is put back in free
-- roam (or where their lost return says): a race's world is for its racers.
-- One left there (by a race before a restart of races, whose world has the
-- same number, or a return that went wrong) could walk onto the track and
-- shoot the racers off their bikes.
local function send_strays()
    local r = race
    if not r then return end
    for _, p in players() do
        if p.zone == r.zone and not r.racers[p.id] then
            local home = lost[p.key]
            lost[p.key] = nil
            local back = if home and home.race == p.zone then home.zone else 0
            if set_zone(p.id, back) then
                tell(p.id, "You were in a race's part of the world without racing in it: back to the rest of the world.")
            end
        end
    end
end

-- In a race no one shoots, hits or blows up a racer or a race car: a race is
-- won by driving. Racers' cars still bump and push each other.
local function racer_hit(hit)
    local r = race
    if not r or type(hit) ~= "table" or type(hit.target) ~= "table" then return nil end
    local t = hit.target
    if t.player ~= nil and r.racers[t.player] then return t.player end
    if t.object ~= nil then
        for id, me in r.racers do
            if me.car == t.object then return id end
        end
    end
    return nil
end

on("impact", function(from, hit)
    if not racer_hit(hit) then return true end
    if race.racers[from] and (hit.kind == "vehicle" or hit.kind == "push") then return true end
    return false
end)

local timer = 0
local strays_at = 0
set_interval(250, function()
    strays_at += 1
    if strays_at % 4 == 0 then send_strays() end
    local r = race
    if not r then return end
    -- Racers who changed zone or went quiet are out.
    for _, id in members() do
        local p = player(id)
        if not p then
            remove_racer(id, "You left.")
        elseif p.zone ~= r.zone then
            remove_racer(id, "You left the race's part of the world.")
        end
        if race ~= r then return end
    end
    local t = now()
    if r.state == "lobby" then
        if not r.reminded and r.closesAt - t <= REMIND_AT then
            r.reminded = true
            shout(string.format("The %s race starts in %d seconds. /race join to take part.", r.name, REMIND_AT))
        end
        -- Closed: the count begins once every racer is in their car, or
        -- READY_WAIT later for those still getting there.
        if t >= r.closesAt or r.waitUntil then
            local left = waiting_for(r)
            if left > 0 and not r.waitUntil then
                r.waitUntil = t + READY_WAIT
                r.closesAt = r.waitUntil
                announce(string.format("Waiting up to %d seconds for %s to get into their car%s.", READY_WAIT,
                    if left == 1 then "1 racer" else left .. " racers", if left == 1 then "" else "s"))
                send_standings()
                send_starts(-1)
            elseif left == 0 or t >= r.closesAt then
                begin_count(r)
                send_starts(-1)
            end
        end
    elseif r.state == "countdown" and t >= r.startAt then
        r.state = "running"
        announce("Go!")
    elseif r.state == "running" then
        if t - r.startAt > RUN_LIMIT then return finish_race("Time is up.") end
        if r.firstAt and t - r.firstAt > FINISH_GRACE then return finish_race("Time is up.") end
        for _, id in members() do
            if r.racers[id].needCar then replace_car(r, id) else watch(r, id, t) end
        end
    end
    if r.state ~= "running" then
        for _, id in members() do bring_car(r, id) end
    end
    if race == r then send_cars(r) end
    timer += 1
    if timer % 4 == 0 then send_standings() end
end)

-- A held racer may change mode without leaving the grid.
net.on("sixm:mode", function(src, on)
    local home = homes[src]
    if not home then return end
    if on == true then home.zone = 1
    elseif home.zone == 1 then home.zone = 0 end
end)

on("player_joined", function(p)
    -- A fresh join starts at zero. Never replay a stale home over that.
    local home = lost[p.key]
    lost[p.key] = nil
    local current = player(p.id)
    if home and current and current.key == p.key and current.zone == home.race then
        set_zone(p.id, home.zone)
    end
    send_starts(p.id)
end)

on("player_left", function(p)
    drafts[p.id] = nil
    remove_racer(p.id, "You left.")
end)

on("resource_stopping", function()
    if race then finish_race("Races were turned off on this server.") end
end)


-- Pressed at a race's start or its organizer (wherever they stand): open
-- it, or join it if it is the one open.
net.on("race:open", function(src, name)
    if type(name) ~= "string" then return end
    local _, shown = shown_names()
    local def = if shown[name] then saved_races()[name] else nil
    if not def then return tell(src, "There is no race by that name.") end
    local p = player(src)
    if not present(p) or (flat(p.pos, def.points[1]) > START_REACH + SLACK
        and flat(p.pos, organizer_spot(def)) > START_REACH + SLACK) then
        return tell(src, "Go to the race's organizer to open it.")
    end
    if race then
        if race.name == name and race.state == "lobby" then return join(src) end
        if race.racers[src] then return tell(src, "You are already in a race.") end
        return tell(src, string.format("The %s race is on. Wait for it to end.", race.name))
    end
    open(src, name, def)
end)

net.on("race:hit", function(src, n, index)
    local r = race
    if not r or r.serial ~= n or r.state ~= "running" or now() < r.startAt then return end
    local me = r.racers[src]
    if not me or me.done then return end
    if index ~= me.next then return net.emit(src, "race:progress", r.serial, me.next, false) end
    local p = player(src)
    local cp = r.points[index]
    if not cp or not present(p, r.zone) or flat(p.pos, cp) > RADIUS + SLACK
        or math.abs(p.pos.z - cp.z) > HEIGHT + SLACK or (me.car and not driving(p, me)) then
        return net.emit(src, "race:progress", r.serial, me.next, false)
    end
    me.next += 1
    if me.next > #r.points then return finish(src) end
    net.emit(src, "race:progress", r.serial, me.next, true)
end)

---------------------------------------------------------------------------
-- Commands

local HELP = "Use /race join, /race leave, /race list or /race status. Admins: /race new <name>, /race edit <name>, "
    .. "/race cp, /race undo, /race car <model>, /race time <hh:mm>, /race weather <name>, /race ghost on|off, /race organizer [start], /race save, "
    .. "/race delete <name>, /race start, /race end."

local function status(src)
    local r = race
    if not r then return tell(src, "No race is on. Go to a race's start on the map to open one.") end
    local names = {}
    for _, id in members() do table.insert(names, clean(r.racers[id].name)) end
    tell(src, string.format("The %s race: %s, %d checkpoints, racers: %s.", r.name, r.state,
        #r.points - 1, if #names > 0 then table.concat(names, ", ") else "none"))
end

local function admin(src)
    if is_admin(src) then return true end
    tell(src, "Only admins can define races.")
    return false
end

-- The race an admin is defining, or a hint.
local function draft(src)
    if not admin(src) then return nil end
    local d = drafts[src]
    if not d then tell(src, "Start with /race new <name>, or /race edit <name>.") end
    return d
end

-- The admin's game is told what they are defining (or nil), so it can show
-- it and add a checkpoint at a key (E, or D-pad left) as well as at /race cp.
local function drafting(src)
    local d = drafts[src]
    if d then net.emit(src, "race:draft", d.name, math.max(0, #d.points - 1), #d.points > 0)
    else net.emit(src, "race:draft", nil) end
end

local function describe(d)
    return string.format("%s: %d checkpoints, car %s, %02d:%02d, %s%s%s", d.name, math.max(0, #d.points - 1),
        d.carName or d.car, d.hour, d.minute, d.weather, if d.ghost then ", no collisions" else "",
        if d.organizer then ", its organizer placed" else "")
end

local function name_arg(src, args)
    local name = string.lower(args[2] or "")
    if #name == 0 or #name > 24 or not name:match(NAME) then
        tell(src, "Name it with up to 24 letters, digits, - or _.")
        return nil
    end
    return name
end

local commands = {}

function commands.new(src, args)
    if not admin(src) then return end
    local name = name_arg(src, args)
    if not name then return end
    if saved_races()[name] then return tell(src, "There is a race by that name. /race edit " .. name .. " changes it.") end
    drafts[src] = {name = name, points = {}, car = DEFAULT_CAR, carName = "tulip", hour = 12, minute = 0, weather = "clear"}
    tell(src, string.format("Defining the %s race. /race cp (or E) at the start line, then at each "
        .. "checkpoint in order; /race car, /race time, /race weather, /race ghost and /race organizer set the rest; /race save when done.", name))
    drafting(src)
end

function commands.edit(src, args)
    if not admin(src) then return end
    local name = name_arg(src, args)
    if not name then return end
    local def = saved_races()[name]
    if not def then return tell(src, "No race by that name. /race list shows them.") end
    local points = {}
    for i, p in def.points do points[i] = {x = p.x, y = p.y, z = p.z} end
    drafts[src] = {name = name, points = points, car = def.car, hour = def.hour, minute = def.minute, weather = def.weather,
        ghost = def.ghost, organizer = def.organizer}
    tell(src, "Editing " .. describe(drafts[src]) .. ". /race save when done.")
    drafting(src)
end

local function add_point(src, d, pos)
    if #d.points >= MAX_POINTS then return tell(src, string.format("A track has at most %d points.", MAX_POINTS)) end
    local last = d.points[#d.points]
    if last and flat(last, pos) < GAP then
        return tell(src, string.format("Too close to the last point: keep %d m apart.", GAP))
    end
    table.insert(d.points, {x = pos.x, y = pos.y, z = pos.z})
    tell(src, if #d.points == 1 then "Start line set. Drive on and add checkpoints with E or /race cp."
        else string.format("Checkpoint %d added.", #d.points - 1))
    drafting(src)
end

-- The point where the admin is now, by the server's own copy of where.
local function add_here(src, d)
    local p = player(src)
    if not present(p) then return tell(src, "Your position isn't known yet. Try again in a moment.") end
    add_point(src, d, p.pos)
end

-- A racer's game found the race's car past repair and put them back on foot:
-- a new car at their last checkpoint (not more often than NEW_CAR_WAIT).
net.on("race:wrecked", function(src, n)
    local r = race
    if not r or r.serial ~= n or r.state ~= "running" then return end
    local me = r.racers[src]
    if not me or me.done or me.needCar or (me.carAt and now() - me.carAt < NEW_CAR_WAIT) then return end
    me.needCar = true
end)

-- A client whose script (re)started after the list went out asks for it.
net.on("race:ask", function(src)
    send_starts(src)
    if drafts[src] then drafting(src) end
end)

-- E (or D-pad left) while defining a race: a point where the admin is, as /race cp.
net.on("race:cp", function(src)
    local d = drafts[src]
    if d and is_admin(src) then add_here(src, d) end
end)

function commands.cp(src, args)
    local d = draft(src)
    if not d then return end
    if #args >= 4 then
        local x, y, z = tonumber(args[2]), tonumber(args[3]), tonumber(args[4])
        if not (valid(x) and valid(y) and valid(z)) then return tell(src, "Use /race cp, or /race cp <x> <y> <z>.") end
        return add_point(src, d, {x = x, y = y, z = z})
    end
    add_here(src, d)
end

function commands.undo(src)
    local d = draft(src)
    if not d then return end
    if #d.points == 0 then return tell(src, "The track has no points.") end
    table.remove(d.points)
    tell(src, string.format("Removed. The track has %d points.", #d.points))
    drafting(src)
end

function commands.car(src, args)
    local d = draft(src)
    if not d then return end
    local wanted = string.lower(args[2] or "")
    local model = CARS[wanted] or wanted:gsub("^0x", "")
    if #model == 0 or #model > 16 or not model:match("^%x+$") or model:match("^0+$") then
        return tell(src, "Give a car by name (tulip) or its model hash in hex.")
    end
    d.car, d.carName = model, if CARS[wanted] then wanted else nil
    tell(src, "Car set: " .. (d.carName or d.car) .. ".")
end

function commands.time(src, args)
    local d = draft(src)
    if not d then return end
    local h, m = string.match(args[2] or "", "^(%d+):(%d+)$")
    h, m = tonumber(h), tonumber(m)
    if not h or h > 23 or m > 59 then return tell(src, "Give the time as hh:mm, 00:00 to 23:59.") end
    d.hour, d.minute = h, m
    tell(src, string.format("Time set: %02d:%02d.", h, m))
end

function commands.weather(src, args)
    local d = draft(src)
    if not d then return end
    local w = string.lower(args[2] or "")
    if not known_weather(w) then return tell(src, "Weathers: " .. table.concat(WEATHERS, ", ") .. ".") end
    d.weather = w
    tell(src, "Weather set: " .. w .. ".")
end

-- `/race ghost on|off`: the racers' cars pass through each other the whole
-- race (on), or only off the grid and for a moment after a reset (off).
function commands.ghost(src, args)
    local d = draft(src)
    if not d then return end
    local v = string.lower(args[2] or "")
    if v ~= "on" and v ~= "off" then
        return tell(src, "/race ghost on: the cars pass through each other the whole race; off: they collide after the start.")
    end
    d.ghost = v == "on"
    tell(src, if d.ghost then "Ghost race: no collisions between the cars." else "The cars collide after the start.")
end

function commands.organizer(src, args)
    local d = draft(src)
    if not d then return end
    if string.lower(args[2] or "") == "start" then
        d.organizer = nil
        return tell(src, "The organizer stands beside the start line.")
    end
    local p = player(src)
    if not present(p) then return tell(src, "Your position isn't known yet. Try again in a moment.") end
    d.organizer = {x = p.pos.x, y = p.pos.y, z = p.pos.z}
    tell(src, "The organizer stands here, facing the start line. /race organizer start puts them back beside it.")
end

function commands.save(src)
    local d = draft(src)
    if not d then return end
    if #d.points < 2 then return tell(src, "A race needs a start line and at least one checkpoint.") end
    local all = store.get("races") or {}
    -- Only the host's own races count: those that came with the server
    -- give way to them.
    local count = 0
    for name in saved_races() do
        if own_race(name) then count += 1 end
    end
    if not own_race(d.name) and count >= MAX_RACES then
        return tell(src, string.format("There are %d races already: /race delete one first.", MAX_RACES))
    end
    all[d.name] = stored(d)
    store.set("races", all)
    -- Saved, the definition is done: /race edit takes it up again.
    drafts[src] = nil
    tell(src, "Saved " .. describe(d) .. ". Its start is on everyone's map.")
    drafting(src)
    send_starts(-1)
end

function commands.delete(src, args)
    if not admin(src) then return end
    local name = name_arg(src, args)
    if not name then return end
    if not saved_races()[name] then return tell(src, "No race by that name.") end
    if race and race.name == name then return tell(src, "That race is on. /race end first.") end
    for _, key in {"races", "tracks"} do
        local all = store.get(key)
        if all and all[name] ~= nil then
            all[name] = nil
            store.set(key, all)
        end
    end
    -- One that comes with the server stays deleted here.
    if bundled()[name] ~= nil then
        local all = kept("races")
        all[name] = false
        store.set("races", all)
    end
    tell(src, "Deleted the " .. name .. " race.")
    send_starts(-1)
end

function commands.list(src)
    local names = shown_names()
    tell(src, if #names > 0 then "Races: " .. table.concat(names, ", ") .. ". Go to one's start on the map to open it."
        else "No races yet. An admin makes one with /race new <name>.")
end
commands.tracks = commands.list

function commands.join(src)
    join(src)
end

function commands.leave(src)
    if not race or not race.racers[src] then return tell(src, "You are not in a race.") end
    local name = clean(race.racers[src].name)
    remove_racer(src, "You left the race.")
    if race then announce(string.format("%s left the race.", name)) end
end

-- The one who opened it (or an admin) needn't wait for the others.
function commands.start(src)
    local r = race
    if not r then return tell(src, "No race is open.") end
    if src ~= r.opener and not is_admin(src) then return tell(src, "Only whoever opened the race can start it early.") end
    if r.state ~= "lobby" then return tell(src, "The race has already started.") end
    begin_count(r)
    send_starts(-1)
end

commands["end"] = function(src)
    if not race then return tell(src, "No race is on.") end
    if src ~= 0 and src ~= race.opener and not is_admin(src) then return tell(src, "Only whoever opened the race can end it.") end
    finish_race("The race was called off.")
    tell(src, "Race ended.")
end

commands.status = status

register_command("race", function(src, args)
    local verb = string.lower(args[1] or "status")
    local f = commands[verb]
    if not f then return tell(src, HELP) end
    if src == 0 and verb ~= "status" and verb ~= "end" and verb ~= "list" and verb ~= "tracks" and verb ~= "delete" then
        return tell(src, "From the console: race status, race end, race list or race delete <name>.")
    end
    f(src, args)
end, {help = "car races: /race join, leave, list, status; admins: new, edit, cp, undo, car, time, weather, ghost, organizer, save, delete, start, end",
    usage = "/race <join | leave | list | status | start | end>",
    details = {"join, leave: the race open at the start you are at", "list: the races; status (or nothing): the race on now",
        "start, end: for whoever opened the race, or an admin",
        "admins: new <name>, edit <name>, cp (a checkpoint here), undo, car <model>, time <hh:mm>, weather <name>, save, delete <name>",
        "admins: ghost on|off (cars pass through each other), organizer [start] (where its organizer stands)"},
    complete = {{"join", "leave", "list", "status", "start", "end", "new", "edit", "cp", "undo", "car", "time", "weather",
        "ghost", "organizer", "save", "delete"}}})

-- Players already here when races (re)start see the starts too.
send_starts(-1)
