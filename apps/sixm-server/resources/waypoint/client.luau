local invite, pending, seq = nil, nil, 0
-- What the server lets this player do; until it says, as before it could.
local rights = {travel=true, share=true, player=true, admin=false}

-- The page in F3; an open invitation stands first.
local function publish()
    if type(ui.page) ~= "function" then return end
    local rows = {
        {id="travel",label="Go to my map marker"},
        {id="share",label="Invite everyone to my map marker"},
    }
    if invite then
        table.insert(rows, 1, {id="go",label=("Meet #%d %s"):format(invite.id, invite.label)})
        table.insert(rows, 2, {id="off",label="Decline the invitation"})
    else
        table.insert(rows, {id="off",label="Take my invitations back"})
    end
    ui.page({title="Map marker", rows=rows})
end
local function settle(value)
    invite = value
    publish()
end

local function available()
    return type(waypoint) == "function" and me() and roster_session().mode == "free"
end

net.on("waypoint:invite", function(token, id, label, x, y, z)
    if not available() then return end
    settle({token=token, id=id, label=label, x=x,y=y,z=z, expires=now()+300})
    ui.notify(string.format("#%d %s wants to meet you. F3, Map marker, or /meet go takes you there.", id, label), 12000)
end)

net.on("waypoint:end", function(token)
    if invite and token == invite.token then settle(nil) end
end)

net.on("waypoint:access", function(r)
    if type(r) ~= "table" then return end
    rights = {travel=r.travel == true, share=r.share == true, player=r.player == true, admin=r.admin == true}
    -- Only an admin may turn the sky camera off (older games lack this).
    if teleport.sky_optional then teleport.sky_optional(rights.admin) end
end)

-- The server sends these once, when we join, which can be before this script
-- runs (it may have had to download first): ask for them now. A server that
-- doesn't know the question says nothing, as it always did.
net.emit("waypoint:rights")

local function request(action, target)
    if not available() then return ui.notify("This needs free roam and the newest SixM.") end
    if action == "travel" and not rights.travel then return ui.notify("This server has turned off /tp to your waypoint.") end
    if action == "share" and not rights.share then return ui.notify("This server has turned off /meet.") end
    if teleport.busy() then return ui.notify("You are already on your way.") end
    local x,y,z
    if action == "go" then
        if not invite or now() >= invite.expires then return ui.notify("Nobody has invited you.") end
        x,y,z,target = invite.x,invite.y,invite.z,invite.token
    else
        x,y,z = waypoint()
        if not x then return ui.notify("Place a waypoint on the map, then type /tp.") end
    end
    seq += 1
    if action ~= "share" then pending = {seq=seq, token=target, x=x,y=y,z=z, expires=now()+3} end
    net.emit("waypoint:ask", action, target, seq, x, y, z)
end

-- JSON may round a promoted f32 by a few double ulps. This relative
-- tolerance is below the smallest relative f32 spacing (2^-24).
local function echoed(original, value)
    return type(value) == "number" and math.abs(value-original) <= math.abs(original)*1e-12
end

net.on("waypoint:ok", function(n, token, x, y, z)
    local a = pending
    if not a or n ~= a.seq or token ~= a.token then return end
    pending = nil
    if now() >= a.expires or not available() or teleport.busy() then return end
    if not (echoed(a.x,x) and echoed(a.y,y) and echoed(a.z,z)) then return end
    if token == 0 then
        local px,py,pz = waypoint()
        if px ~= a.x or py ~= a.y or pz ~= a.z then return ui.notify("Your marker has moved. Try again.") end
    elseif not invite or invite.token ~= token or now() >= invite.expires then return end
    if token ~= 0 then settle(nil) end
    teleport.to(a.x,a.y,a.z,true)
end)

local function cancel()
    pending = nil
    settle(nil)
    net.emit("waypoint:off")
end

-- The other players here, and where I am.
local function others()
    local out, mine = {}, me()
    for _, p in players() do
        if type(p) == "table" and type(p.id) == "number" and type(p.name) == "string" and (not mine or p.id ~= mine.id) then
            table.insert(out, p)
        end
    end
    return out
end

-- Only explicit tokens in BOTH positions can request a move.
local function explicit(word)
    return word:match("^#%d+$") or word:lower():match("^@[spra]$")
end

local function nearest()
    local mine = me()
    local here = mine and player(mine.id)
    local at = here and here.pos
    local best, gap = nil, math.huge
    for _, p in others() do
        local there = player(p.id)
        local pos = there and there.pos
        if at and pos then
            local d = (pos.x-at.x)^2 + (pos.y-at.y)^2 + (pos.z-at.z)^2
            if d < gap then best, gap = p, d end
        end
    end
    return best
end

local function to_player(who)
    if not rights.player then return ui.notify("This server has turned off /tp to players.") end
    if teleport.busy() then return ui.notify("You are already on your way.") end
    if type(teleport.player) ~= "function" then return ui.notify("This needs the newest SixM.") end
    teleport.player(who)
end

-- /tp: to your waypoint, to a player, or (admins) other players somewhere.
local function tp(_, args)
    if #args == 0 then return request("travel", 0) end
    local text = table.concat(args, " ")
    -- `--force` last: admins are moved too.
    local force = #args == 3 and args[3]:lower() == "--force"
    if (#args == 2 or force) and explicit(args[1]) and explicit(args[2]) then
        if not rights.admin then return ui.notify("Only an admin can move other players.") end
        if args[1]:lower() == "@s" then return ui.notify("To visit someone, use /tp #id.") end
        if args[2]:lower() == "@a" then return ui.notify("Choose one destination.") end
        return execute("move " .. text)
    end
    if #args == 1 and args[1]:sub(1,1) == "@" then
        local s = string.lower(args[1])
        if s == "@s" then return ui.notify("That's you.") end
        if s == "@p" then
            local p = nearest()
            if not p then return ui.notify("Nobody else is here.") end
            return to_player("#" .. p.id)
        end
        if s == "@r" then
            local list = others()
            if #list == 0 then return ui.notify("Nobody else is here.") end
            return to_player("#" .. list[math.random(#list)].id)
        end
        if s == "@a" then return ui.notify("/tp @a #id requests a group move (admins only).") end
        return ui.notify("Use @p (the nearest player), @r (anyone), @s (you) or, for admins, @a (everyone).")
    end
    return to_player(text)
end

register_command("tp", tp, {help="go to your waypoint, or to a player: /tp [name]",
    usage="/tp [name, #id, @p or @r]   admins: /tp <who> <to>",
    details={
        "nothing: go to your waypoint (place one on the map first)",
        "name: the start of a player's name, e.g. /tp An; Tab inserts #id",
        "#id: a player's number, from /players, e.g. /tp #5",
        "@p: the nearest player   @r: a random player",
        "admins: use #id or selectors for BOTH values, e.g. /tp #2 @s",
        "admins: @a only first (group), @s only second (you); @p may be you",
        "admins: add --force to move other admins too, e.g. /tp @a @s --force",
    }})
register_command("tpwp", function()
    if type(teleport.player) ~= "function" then return request("travel", 0) end
    ui.notify("/tpwp is gone: place a waypoint on the map and type /tp.")
end)
register_command("meet", function(_,args)
    if #args == 0 then return request("share",0) end
    if #args == 1 then
        if args[1] == "go" then return request("go",0) end
        if args[1] == "off" then return cancel() end
        local id = args[1]:match("^#(%d+)$")
        if id and tonumber(id) > 0 and tonumber(id) <= 4294967295 then return request("share",tonumber(id)) end
    end
    ui.notify("/meet invites everyone to your map marker, /meet #2 one player. /meet go accepts, /meet off ends it.")
end, {help="meet friends at your map marker: /meet [#id, go or off]", usage="/meet [#id | go | off]",
    details={"nothing: invite everyone here to your waypoint", "#id: invite one player, e.g. /meet #2",
        "go: accept an invitation and go there", "off: take your invitations back, or decline one"},
    complete = {{"go", "off"}}})
on("resource_stopping", function() pending, invite = nil, nil end)

on("resource_started", publish)
on("menu_select", function(id)
    if id == "travel" or id == "share" or id == "go" then request(id,0)
    elseif id == "off" then cancel() end
end)
