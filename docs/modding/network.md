# Web requests and WebSockets

Server scripts can call web services and hold WebSockets open, but only to
the hosts the server's owner allows in `server.toml`. Without that, they reach
nothing. Scripts in a player's game and resource pages never get any network.

This page shows how a resource uses it. Every rule and limit for owners is in
[server.toml: Web requests from scripts](../hosting/server-toml.md#web-requests-from-scripts-network).
Every argument is in the [script reference](reference.md) (`http.request`,
`ws.connect`, `PerformHttpRequest`).

## Set it up

The owner lists the hosts. `allow` is for every resource. A host under
`[network.resources]` is only for the resource named there, by its folder
name. A resource reaches both lists.

```toml
[network]
allow = ["discord.com"]

[network.resources]
bridge = ["127.0.0.1:4000"]
```

Here every resource may call `https://discord.com`, and only the `bridge`
resource may open `ws://127.0.0.1:4000`. Restart the server after a change.

An entry is a host and a port. `discord.com` means port 443. A local address
needs its port, like `127.0.0.1:4000`. A public host is only reached with
`https://` or `wss://`.

## Web requests

`http.request(options, callback)` sends one request. The callback runs in a
later tick, never during the call. It gets `status, body, headers, err`.

This resource posts to a Discord webhook when a player joins:

`resource.toml`
```toml
description = "Joins to Discord"
version = "1.0"
server_scripts = ["secret.luau", "server.luau"]
```

`secret.luau`, kept out of version control (see [Secrets](#secrets))
```lua
WEBHOOK = "https://discord.com/api/webhooks/123/abc"
```

`server.luau`
```lua
local function announce(text)
	http.request({
		url = WEBHOOK,
		method = "POST",
		headers = { ["Content-Type"] = "application/json" },
		body = json.encode({ content = text }),
	}, function(status, body, headers, err)
		if status == 0 then
			print("webhook not sent: " .. err)
		elseif status >= 300 then
			print("webhook answered " .. status)
		end
	end)
end

on("player_joined", function(p)
	announce(p.name .. " joined")
end)
```

A plain address is a GET: `http.request("https://discord.com/api/v10/gateway", cb)`.

### Redirects

The other side chooses where a redirect goes, so by default your data only
goes on to the place you sent it:

- `redirect = "same-origin"` (the default): a redirect to the same scheme,
  host and port is followed, with the method, body and headers. One to another
  origin is not: your callback gets the redirect itself as the reply, its
  status (such as 302) and its `location` header, and the server log says so
  once. Ask the new address yourself if you trust it.
- `redirect = "follow"`: a redirect to another origin is followed too, if the
  resource may reach it. `Authorization`, `Proxy-Authorization` and `Cookie`
  stay behind. Your other headers go on, and so does the body after a 307 or
  308. Only use it when you're happy for both to reach the new host.
- `redirect = "manual"`: no redirect is followed.

A redirect from a public host to a local or private address is always refused,
whatever you choose: your entries for local services are for asking them
directly. At most 5 redirects are followed, and each one is checked like the
first request.

```lua
http.request({ url = "https://example.com/download", redirect = "follow" }, cb)
```

## WebSockets

`ws.connect(url, options?, handlers)` returns a socket `{send, close}` at
once. It opens later. The handlers are `open()`, `message(text)`,
`close(code, reason)` and `error(err)`, and each runs in a later tick.

- What you `send` before `open` waits in the queue and goes out once it opens.
- `send` returns `true`, or `false` and the reason. It doesn't raise for a
  full queue or a closed socket, so check the result.
- Only text messages. A binary message from the other side closes the socket
  (code 1003).
- Failed before it opened: only `error` comes. Once open, `close` comes
  exactly once, also after an `error`.
- The server pings a quiet socket after 20 seconds and gives it up after 60
  seconds without an answer.
- When the resource stops or restarts, its sockets close and no callbacks
  come. Reconnecting is the script's job.

This resource keeps a socket to a local service and reconnects when it drops,
waiting longer each time:

`server.luau`
```lua
local URL = "ws://127.0.0.1:4000"
local sock
local wait_ms = 1000

local connect

local function retry()
	set_timeout(wait_ms, connect)
	wait_ms = math.min(wait_ms * 2, 60000)
end

connect = function()
	local opened = false
	sock = ws.connect(URL, { headers = { ["X-Client"] = resource } }, {
		open = function()
			opened = true
			wait_ms = 1000
			sock.send(json.encode({ type = "hello", server = resource }))
		end,
		message = function(text)
			local ok, msg = pcall(json.decode, text)
			if ok and type(msg) == "table" and msg.type == "say" then
				print("bridge says: " .. tostring(msg.text))
			end
		end,
		close = function(code, reason)
			print("bridge closed: " .. code .. " " .. reason)
			retry()
		end,
		error = function(err)
			print("bridge error: " .. err)
			-- Once open, close follows and retries; before that, nothing else comes.
			if not opened then
				retry()
			end
		end,
	})
end

connect()

register_command("bridge", function(source, args, raw)
	local ok, why = sock.send(json.encode({ type = "say", text = table.concat(args, " ") }))
	if not ok then
		print("not sent: " .. why)
	end
end, { restricted = true })
```

## When it fails

A request that is refused or fails before a reply gets status 0, no body and
the reason in `err`. A socket gets its `error` handler. Nothing raises, except
a wrong argument and too many waiting at once (256 callbacks, or 256 sockets).

The reasons you will see most:

- `network off: server.toml has no [network]`: the owner hasn't turned it on.
- `… is not allowed for this resource: add it to [network] in server.toml`:
  the host and port are in no list for this resource. Check the port too:
  `discord.com` frees 443, not 8443.
- `…: public hosts need https:// or wss://`: an unencrypted address to a
  public host.
- `… leads to a local or private address: …`: a public name points into a
  home or local network. The owner writes that address itself instead.
- `busy: …` and `rate limited: …`: over a limit. Try again later.
- `no answer within 30 s`: the whole request, or the opening of a socket, took
  longer than `timeout_ms`.
- `… answered 302 …, not a WebSocket`: WebSockets don't follow redirects.

The server window says once when a resource first connects to a host, and
once when a host is first refused for a resource, with the reason.

## Limits

Each limit is for one resource and can be changed by the owner. The defaults:

- 16 requests open at once, 10 started a second.
- 1 MiB sent per request (address, headers, body), 4 MiB of reply body.
- 30 seconds for a whole request, redirects included, and for a socket to open.
- 4 WebSockets open at once.
- 64 KiB per message, both ways. 50 messages sent a second, all sockets
  together. 64 messages waiting to go out on one socket.
- 32 MiB in memory: requests not yet answered, replies (headers and body) and
  messages your scripts haven't had yet, messages not yet sent, and what each
  connection may read before the server knows what it is (64 KiB per request,
  2 × 64 KiB + 64 KiB per open socket). When it is full,
  what comes in waits (the other side is slowed down, nothing is lost), and a
  new request or `send` is refused with `busy: ... ([network] queued_bytes)`.

The whole server has at most 64 requests and 64 WebSockets open at once, and
256 MiB waiting in memory for all resources together. A
script that reads slowly doesn't lose messages: the server stops reading from
that socket until the script catches up.

Callbacks run in small batches each tick. Requests and sockets take turns, and
so do resources: a resource that always has callbacks waiting can't hold up the
others, but it does get slower when they're busy too.

## What is refused, and why

- **Unencrypted traffic to the internet.** `http://` and `ws://` work only to
  addresses on the owner's own machine or network. Everything else needs
  `https://` or `wss://` with a valid certificate, so nobody on the way can
  read or change it.
- **Private addresses through a name.** A name is looked up once and the
  server connects to exactly the addresses it checked. If any of them is local
  or private, the request is refused. Otherwise a name someone else controls
  could lead a script into the owner's network.
- **Hosts nobody listed.** A resource can't send data anywhere the owner
  didn't choose.
- **Paths and wildcards in entries.** An entry is a host and a port. To keep
  two services apart, the owner gives each its own port or host name.

## Porting from FiveM

`PerformHttpRequest(url, cb, method, data, headers)` works on the server, with
the same rules and limits as `http.request`. On a network or policy failure
`cb` gets status 0, as FiveM scripts expect. In a player's game it always
answers status 0.

Redirects differ from FiveM. FiveM follows them anywhere. Here only redirects
to the same origin are followed (see [Redirects](#redirects)), and the script
gets one to another origin as its reply. `options.followLocation = false`
follows none, as in FiveM. To follow one to another origin, pass
`{ redirect = "follow" }` as the sixth argument.

```lua
PerformHttpRequest(GetConvar("webhook", ""), function(status, body, headers)
	if status == 0 then print("webhook not sent") end
end, "POST", json.encode({ content = "Server started" }), { ["Content-Type"] = "application/json" })
```

## Secrets

A webhook address or an API token gives anyone who has it the same access as
your script. Never put one in a client script or a page: every player gets a
copy.

- **FiveM resources** read it with `GetConvar` from the owner's `[convars]`
  in `server.toml`, which players never get. That is the example above.
- **FasterMP resources** (`.luau`) have no `GetConvar` yet, so they can't read
  a secret from `server.toml`. Until they can, put it in a server script of
  its own, as `secret.luau` above, listed first in `server_scripts` and
  nowhere else. Server scripts are never sent to players. Keep that file out
  of version control and out of copies you share. The owner fills it in.
