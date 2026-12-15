--!strict
-- No client event invokes these actions.

local function message(args: { string }): string?
	local text = table.concat(args, " ")
	local length = utf8.len(text)
	if not length or length == 0 or length > 160 then
		return nil
	end
	for _, cp in utf8.codes(text) do
		if cp < 32 or (cp >= 127 and cp <= 159)
			or (cp >= 0x2028 and cp <= 0x202E) or (cp >= 0x2066 and cp <= 0x2069) then
			return nil
		end
	end
	return text
end

local function reject(src: number, why: string)
	print("announce #" .. src .. ": " .. why)
	if src ~= 0 then
		notice(src, why)
	end
end

register_command("announce", function(src, args)
	if not is_admin(src) then
		return reject(src, "only an admin may announce")
	end
	local text = message(args)
	if not text then
		return reject(src, "usage: /announce <message, 1-160 characters>")
	end
	print("announce #" .. src .. ": broadcast")
	net.emit(-1, "chat:add", { kind = "server", text = "An admin: " .. text })
end, { restricted = true, help = "public notice: /announce <message>", usage = "/announce <message>",
	details = { "message: 1 to 160 characters, shown to everyone as from an admin" } })

-- Admins never wait between commands; a player waits a second between
-- invitations they accept.
local ready = {}
local function run(src, action, id, reason, ticket)
	if not is_admin(src) then return end
	local result = moderate(src, action, id, reason, ticket)
	if src == 0 then print(result) elseif result ~= "" then notice(src, result) end
end

-- Refusals each game may send in a second: a player waits on two moves at
-- most (a group's and a single one), so more is noise.
local refusals = {}
on("player_left", function(p) ready[p.id], refusals[p.id] = nil, nil end)

local function target(src, args, action)
	if not is_admin(src) then return end
	local id = tonumber(string.match(args[1] or "", "^#(%d+)$") or "")
	local reason = if #args < 2 then "Removed by an admin" else message({table.unpack(args, 2)})
	if not id or id < 1 or id > 4294967295 or not reason then
		local usage = "Use " .. action .. " #id [reason up to 160 characters]."
		if src == 0 then print(usage) else notice(src, usage) end
		return
	end
	run(src, action, id, reason)
end

register_command("kick", function(src, args)
	if src ~= 0 and args[1] == "list" then return run(src, "list", 0, "") end
	if src ~= 0 and args[1] == "confirm" and #args == 3 then
		local id = tonumber(string.match(args[2], "^#(%d+)$") or "")
		if id and id >= 1 and id <= 4294967295 then
			return run(src, "confirm", id, "Removed by an admin", args[3])
		end
	end
	target(src, args, "kick")
end, {restricted=true, help="Remove a player: /kick #id [reason]", usage="/kick #id [reason]",
	details={"#id: the player's number, from /players", "reason: up to 160 characters, shown to them", "/kick list: who was kicked lately"}, complete={{"list"}}})

register_command("ban", function(src, args)
	-- The server window can ban a Fluxer account, online or not.
	if src == 0 and string.match(args[1] or "", "^fluxer:%d+$") then
		local reason = if #args < 2 then "Removed by an admin" else message({table.unpack(args, 2)})
		if not reason then return print("Use ban fluxer:<id> [reason up to 160 characters].") end
		return run(src, "ban", 0, reason, args[1])
	end
	target(src, args, "ban")
end, {restricted=true, help="Ban a player: /ban #id [reason]", usage="/ban #id [reason]",
	details={"#id: the player's number, from /players", "reason: up to 160 characters, shown to them",
		"/bans lists bans, /unban <number> lifts one", "server window: ban fluxer:<id> bans a Fluxer account"}})

local function number(src, args, action)
	local n = tonumber(string.match(args[1] or "", "^%d+$") or "")
	if #args == 0 and action == "bans" then n = 0 end
	if #args > 1 or not n or n > 4294967295 or (n == 0 and action == "unban") then
		local usage = "Use bans to find the number, then unban <number>."
		if src == 0 then print(usage) else notice(src, usage) end
		return
	end
	run(src, action, n, "")
end

register_command("whitelist", function(src, args)
	run(src, "whitelist", 0, table.concat(args, " "))
end, {restricted=true, help="Manage invitations: /whitelist [on|off|add|remove|refused]",
	usage="/whitelist [on | off | add <who> [name] | remove <number> | refused | <after number>]",
	details={"nothing: the invitations; a number shows those after it", "on: only invited players may join (everyone in now is invited)",
		"off: anyone may join", "add: invite #id, a key, or r<number> from refused, with a name", "remove: take back invitation <number>",
		"refused: who was turned away lately"}, complete={{"on", "off", "add", "remove", "refused"}}})

register_command("bans", function(src, args) number(src, args, "bans") end,
	{restricted=true, help="Show bans: /bans [after number]", usage="/bans [number]", details={"number: show the bans after it"}})
register_command("unban", function(src, args) number(src, args, "unban") end,
	{restricted=true, help="Remove a ban: /unban <number>", usage="/unban <number>", details={"number: the ban's number, from /bans"}})

local function movement(src, args, action)
	local accept = action == "acceptbring"
	if src == 0 then return print("Use this command in Free Roam.") end
	local admin = is_admin(src)
	if not accept and not admin then return end
	if not admin then
		if now() < (ready[src] or 0) then return notice(src, "Please wait a moment before trying again.") end
		ready[src] = now() + 1
	end
	local id = tonumber(string.match(args[1] or "", "^#(%d+)$") or "")
	if not id or id < 1 or id > 4294967295 or #args ~= (if accept then 2 else 1)
		or (accept and not string.match(args[2], "^%d+$")) then
		return notice(src, "Use /" .. action .. " #id" .. (if accept then " code" else ""))
	end
	local reply = moderate(src, action, id, args[2] or "")
	if reply ~= "" then notice(src, reply) end
end

-- Admins moving players at once (/tp <who> <to>, which the waypoint
-- resource's /tp turns into /move): "admin", or "off" for nobody.
local moves = "admin"

-- The players `word` names, for `src`: #id or a selector
-- (@s you, @p the nearest, which can be you, @r anyone else). Nil and why when it names nobody.
local function pick(src: number, word: string): ({ any }?, string?)
	local here = {}
	for _, p in players() do
		if p.zone == 0 then table.insert(here, p) end
	end
	local me = player(src)
	local s = string.lower(word)
	if s == "@s" then
		return if me then { me } else nil, "You aren't in the game."
	elseif s == "@r" then
		local all = {}
		for _, p in here do
			if p.id ~= src then table.insert(all, p) end
		end
		return if #all > 0 then { all[math.random(#all)] } else nil, "Nobody else is here."
	elseif s == "@p" then
		local at = me and me.pos
		if not at then return nil, "Your position isn't known yet." end
		local best, gap = nil, math.huge
		for _, p in here do
			if p.pos then
				local d = (p.pos.x-at.x)^2 + (p.pos.y-at.y)^2 + (p.pos.z-at.z)^2
				if d < gap then best, gap = p, d end
			end
		end
		return if best then { best } else nil, "Nobody is near."
	elseif string.sub(s, 1, 1) == "@" then
		return nil, "Use @s (you), @p (the nearest), @r (anyone) or @a (everyone)."
	end
	local id = tonumber(string.match(word, "^#(%d+)$") or "")
	if id then
		local p = player(id)
		return if p and p.zone == 0 then { p } else nil, "Nobody here has the number #" .. id .. "."
	end
	return nil, "Use a player #id or selector, not a name."
end

-- One timer settles every move asked for (and sends a group's batches):
-- it runs while anything is waiting to arrive.
local ticking = false
local function step_group()
	if step_move_group(moves == "admin") then
		set_timeout(500, step_group)
	else
		ticking = false
	end
end
local function watch()
	if not ticking then
		ticking = true
		set_timeout(500, step_group)
	end
end

-- A game that won't make the move it was asked for says why (its own words).
net.on("moderation:refused", function(src: number, reason: any)
	if type(reason) ~= "string" then return end
	local r = refusals[src]
	if not r or now() >= r.reset then
		r = {reset=now() + 1, left=2}
		refusals[src] = r
	end
	if r.left == 0 then return end
	r.left -= 1
	move_refused(src, reason)
end)

register_command("move", function(src, args)
	if src == 0 then return print("Use this command in Free Roam.") end
	if moves ~= "admin" then return notice(src, "This server has turned off moving other players.") end
	if not is_admin(src) then return notice(src, "Only an admin can move other players.") end
	-- `--force` last: other admins are moved too.
	local force = #args == 3 and string.lower(args[3]) == "--force"
	if #args ~= 2 and not force then return notice(src, "Use /move <who> <to> [--force], e.g. /move #5 @s.") end
	local from, target = string.lower(args[1]), string.lower(args[2])
	if from == "@s" then return notice(src, "You can't move yourself with /move. Use /tp to visit.") end
	if target == "@a" then return notice(src, "Choose just one destination player.") end
	local to, where = pick(src, target)
	if not to then return notice(src, where or "Nowhere to go.") end
	local dest = to[1]
	if from == "@a" then
		local reply = moderate(src, "tp_group", dest.id, if force then "force" else "")
		watch()
		return notice(src, reply)
	end
	local who, why = pick(src, from)
	if not who then return notice(src, why or "Nobody to move.") end
	if who[1].id == src then return notice(src, "That selects you. Use /tp to visit.") end
	if who[1].id == dest.id then return notice(src, "That's the same player.") end
	local reply = moderate(src, "tp", who[1].id, tostring(dest.id) .. (if force then " force" else ""))
	watch()
	notice(src, reply)
end, {restricted=true, help="Request to move other players",
	usage="/move <who> <to> [--force]",
	details={"who: #id, @p (nearest), @r (someone else) or @a (everyone else except admins)",
		"to: #id, @s (you), @p or @r, e.g. /move @a @s",
		"--force: move other admins too, e.g. /move @a @s --force"}})

register_command("goto", function(s,a) movement(s,a,"goto") end, {restricted=true, help="Visit a player: /goto #id",
	usage="/goto #id", details={"#id: the player to go to, from /players; they are told"}})
register_command("bring", function(s,a) movement(s,a,"bring") end, {restricted=true, help="Invite a player: /bring #id",
	usage="/bring #id", details={"#id: the player to invite over; they choose to come (/tp #id @s requests a move without consent)"}})
register_command("acceptbring", function(s,a) movement(s,a,"acceptbring") end, {help="Accept an invitation: /acceptbring #id code",
	usage="/acceptbring #id <code>", details={"#id and code: as the admin's invitation says"}})
