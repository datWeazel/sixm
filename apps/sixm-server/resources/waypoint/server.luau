-- Who may use each kind of /tp: "all", "admin" or "off".
--   travel: /tp on its own, to your marker; and accepting an invitation
--   share:  /meet, inviting others to your marker
--   player: /tp <name or #id>, /tp @p (the nearest player), /tp @r (anyone)
-- Admins moving other players (/tp <who> <to>, @a) is `moves` in the
-- moderation resource.
local access = {travel="all", share="all", player="all"}
local invites, cooldown, shareAfter, asked = {}, {}, {}, {}
local serial = 0

local function allowed(id, role)
    return role == "all" or (role == "admin" and is_admin(id))
end

local function ready(p)
    return p and p.pos and p.zone == 0
end

local function valid(n)
    return type(n) == "number" and math.abs(n) < 100000
end

local function remove(id)
    local a = invites[id]
    invites[id] = nil
    if a and player(id) then net.emit(id, "waypoint:end", a.token) end
end

local function clear(id)
    for recipient, a in invites do
        if recipient == id or a.sender == id then remove(recipient) end
    end
end

-- Whether each player was an admin when they were last told their rights:
-- `admin add` in the console doesn't restart this, so it is checked again.
local told_admin = {}

on("player_left", function(p)
    cooldown[p.id], shareAfter[p.id], told_admin[p.id], asked[p.id] = nil, nil, nil, nil
    clear(p.id)
end)

-- What each player may do, for their game to say so before asking. The
-- server checks travel and share again; going to a player is done by
-- their game, so this is what holds it.
local function rights(id)
    told_admin[id] = is_admin(id)
    net.emit(id, "waypoint:access", {travel=allowed(id, access.travel), share=allowed(id, access.share),
        player=allowed(id, access.player), admin=is_admin(id)})
end
on("player_joined", function(p) rights(p.id) end)
-- A game whose script wasn't running yet when it joined (it had to download
-- the resource first) missed the line above: it asks once it runs. Each
-- player is answered at most once a second, and only about themselves.
net.on("waypoint:rights", function(src)
    if not player(src) or now() < (asked[src] or 0) then return end
    asked[src] = now() + 1
    rights(src)
end)
on("resource_started", function()
    for _, p in players() do rights(p.id) end
end)

local function current(id, a)
    return a and now() < a.untilTime and ready(player(id)) and ready(player(a.sender))
        and allowed(a.sender, access.share) and allowed(id, access.travel)
end

set_interval(1000, function()
    for id, a in invites do
        if not current(id, a) then remove(id) end
    end
    -- Made an admin, or no longer one, since they were told.
    for _, p in players() do
        if told_admin[p.id] ~= nil and told_admin[p.id] ~= is_admin(p.id) then rights(p.id) end
    end
end)

net.on("waypoint:off", function(src)
    if invites[src] then remove(src) end
    if shareAfter[src] then
        -- Only scan for outgoing invitations once per successful share.
        if shareAfter[src].sent then
            shareAfter[src].sent = false
            clear(src)
        end
    end
end)

net.on("waypoint:ask", function(src, action, target, seq, x, y, z)
    local p = player(src)
    if not p or now() < (cooldown[src] or 0) then return end
    cooldown[src] = now() + 1
    if not ready(p) then return notice(src, "This works in free roam, once you have joined.") end
    if action ~= "share" and action ~= "travel" and action ~= "go" then return end
    local role = if action == "share" then access.share else access.travel
    if not allowed(src, role) then return notice(src, "This server doesn't allow that for you.") end
    if type(seq) ~= "number" or not (seq > 0 and seq <= 2147483647 and seq % 1 == 0) then return end
    if action == "go" then
        local a = invites[src]
        if not current(src, a) or a.token ~= target then return notice(src, "That invitation is no longer open.") end
        net.emit(src, "waypoint:ok", seq, a.token, a.x, a.y, a.z)
        invites[src] = nil
        return
    end
    if not (valid(x) and valid(y) and valid(z)) then return notice(src, "That place can't be used. Pick another one on the map.") end
    if action == "travel" then
        if target == 0 then net.emit(src, "waypoint:ok", seq, 0, x, y, z) end
        return
    end
    if type(target) ~= "number" or target % 1 ~= 0 or target < 0 or target > 4294967295 then return end
    if shareAfter[src] and now() < shareAfter[src].at and not is_admin(src) then return notice(src, "Please wait a moment before inviting again.") end
    -- A failed retry must not forget earlier invitations still in flight.
    local delivered = false
    shareAfter[src] = shareAfter[src] or {sent=false}
    shareAfter[src].at = now()+30
    serial += 1
    local label = p.name:sub(1,24):gsub("[^%w _%-]", "?")
    for _, peer in players() do
        local id = peer.id
        if id ~= src and (target == 0 or target == id) and ready(peer)
            and not invites[id] and allowed(id, access.travel) then
            shareAfter[src].sent = true
            invites[id] = {token=serial, sender=src, untilTime=now()+300, x=x,y=y,z=z}
            net.emit(id, "waypoint:invite", serial, src, label, x, y, z)
            delivered = true
        end
    end
    notice(src, if delivered then "Invitation sent. /meet off takes it back." else "Nobody here can be invited right now.")
end)
