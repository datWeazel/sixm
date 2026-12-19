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

`http.request(options, callback)` sends one request. The callback runs
later, never during the call, as soon as the reply is there. It gets
`status, body, headers, err`.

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
`close(code, reason)` and `error(err)`. Each runs later, never during a
call, as soon as there is something for it.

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
a wrong argument and too many waiting at once (256 callbacks of requests that
started, 256 of requests that were refused, or 256 sockets).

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
- `no free connection within 30 s: …`: the request waited in line all that
  time, behind requests of the same resource that were still open.
- `… answered 302 …, not a WebSocket`: WebSockets don't follow redirects.

The server window says once when a resource first connects to a host, and
once when a host is first refused for a resource, with the reason.

## Limits

Each limit is for one resource and can be changed by the owner. The defaults:

- 16 requests open at once. More than that wait in line for a free
  connection (see [Many requests at once](#many-requests-at-once)).
- Requests started a second: 10 to hosts on the internet, 1000 to local and
  private addresses (see [Your own service](#your-own-service)).
- 1 MiB sent per request (address, headers, body), 4 MiB of reply body.
  Headers are at most 64 KiB, whatever the owner sets: yours on a request or
  a socket's opening, and a reply's.
- 30 seconds for a whole request, redirects included, and for a socket to open.
- 4 WebSockets open at once.
- 64 KiB per message, both ways. 1024 messages waiting to go out on one
  socket.
- Messages sent a second: 50 to hosts on the internet, all those sockets
  together, and 10000 to local and private addresses.
- 32 MiB in memory, counted for as long as the memory is in use:
  - every open request: 1112 KiB for its connection until the connection is
    gone, and its headers and body until the reply's head is in (the body
    until the whole reply is, when there is room for the reply at once);
  - every WebSocket, from `ws.connect` until it has closed: about 1 MiB with
    64 KiB messages (384 KiB + 7 × `message_bytes` + 202 KiB, at least
    832 KiB), for its connection and the messages being read and written;
  - every request that waits in line: its headers and body, and 8 KiB;
  - replies (headers and body) and messages your scripts haven't had yet;
  - messages not yet sent: their text and 64 bytes each.

  When it is full, what comes in waits (the other side is slowed down, nothing
  is lost), and a new request, socket or `send` is refused with
  `busy: ... ([network] queued_bytes)`.

**A host that answers before it has the whole body.** Some hosts send their
reply while your request's body is still on its way, for example to refuse an
upload early. Your callback gets that reply like any other. What the host
gets of the rest of the body depends on room:

- The reply fits in the memory count at once: the body keeps going out while
  the reply comes in, and stops when the reply is complete.
- The reply has to wait for room: the request lets go of its body first, so
  the host gets no more of it. The server doesn't keep a body in memory for a
  reply it can't take yet.

Either way the connection is closed after the reply, and a host that needs
the whole body before it answers never sees a difference.

**Every `https://` request and every `wss://` socket does a full TLS
handshake.** The server doesn't resume earlier TLS sessions. To resume one it
would have to keep a ticket from the host after the connection is gone. The
host chooses how large that ticket is, and it would sit in memory outside
every count above. So a script that calls the same host often pays for a
handshake each time (the host's certificates again, and a little CPU). A WebSocket stays
open, so use one when you talk to a host many times a second.

The whole server has at most 128 requests and 64 WebSockets open at once, and
256 MiB in memory for all resources together, counted the same way. A
script that reads slowly doesn't lose messages: the server stops reading from
that socket until the script catches up. Sending and reading don't wait for
each other: while the other side hasn't taken your message yet, what it sends
still comes in, so both sides may send a burst before either reads. A slow
other side is not a dead one: as long as it takes some of your message, or
sends anything at all, the socket stays. Only 60 seconds in which it takes
nothing and sends nothing end the socket, like a ping without an answer
(`error`, then `close` with 1006).

**When callbacks run.** A reply or a message wakes the script thread, so its
callback runs at once and not at the server's next tick (every 20 ms). Only
time limits how many run: the network callbacks of all resources together get
a tenth of the script thread, 2 ms at a time, and as many run as fit. The
rest of the thread stays with players' events and timers. When there is more
than fits, the rest runs as soon as there is time again, and nothing is lost.

Resources share that time in equal parts. What one resource doesn't need goes
to the others, so a resource that always has callbacks waiting can't hold up
the others, but it does get slower when they're busy too. Within a resource,
requests and sockets take turns. A request that was refused before it started
(`busy`, `rate limited`, a wrong option) gets its callback after
the replies and messages that are ready: asking for more than you may never
slows down what you did get.

## Many requests at once

`open` is how many requests a resource has open at the same moment (16 by
default, up to 128). When you start more, the rest wait in line and start as
connections come free, in the order you called them. So a loop
that starts 100 requests in one go works: 16 go out at once, and the others
follow.

What to know about the line:

- **The time runs from your call.** `timeout_ms` (30 seconds) covers the
  wait and the request together. A request that never got a connection in
  that time fails with `no free connection within 30 s`.
- **The rate counts your calls**, not the starts: a request that waits has
  used its part of `per_second` already.
- **It has an end.** A resource has at most 256 requests under way or
  waiting, counting those whose callback hasn't run yet. One more is refused
  with `busy: 256 requests are under way or wait already`.
- **A waiting request counts its bytes** (headers, body and 8 KiB) against
  `queued_bytes` from your call. Requests may wait with what `queued_bytes`
  has beyond its least for the open connections: about 6 MiB with the
  defaults, enough for 256 requests without a body, or with bodies of 16 KiB
  each. When that is used up, the next one is refused with
  `busy: 16 requests open and no room for more to wait`. An owner who set
  `queued_bytes` to its least has no line at all.
- **Resources don't wait behind each other.** The whole server has 128
  connections for requests. When they are all taken, the next free one goes
  to whoever asked first, and a resource asks for no more than its `open` at
  a time. So a resource with 200 requests waiting doesn't keep another
  resource's single request waiting behind all of them.
- **Stopping the resource** drops what waits, with the rest.

The line evens out a burst. It doesn't make a service faster: if you keep
starting more requests a second than `open` connections can carry (requests
a second × the seconds your service takes for one), the line grows until it
is full and every request has waited. With the default of 16, a service that
answers within 16 ms keeps up with 1000 requests a second; one that takes
50 ms keeps up with 320. For more, the owner raises `open`, or you send a
steady stream over one WebSocket.

## Your own service

A service of your own next to the server, such as a game core in its own
process or a bridge to a database, is reached at a local or private address
(`127.0.0.1:4000`, `192.168.1.5:4000`). Those addresses have rates of their
own, because the service is the owner's and nobody else's to flood:

| | To the internet | To a local or private address |
| --- | --- | --- |
| Requests started a second | 10 (`per_second`) | 1000 (`local_per_second`) |
| Messages sent a second | 50 (`messages_per_second`) | 10000 (`local_messages_per_second`) |

The owner can raise them to 5000 requests and 20000 messages a second. What
counts is the address in your script: `[network]` takes a local or private
address only as the address itself, never through a name.

For a steady stream, use one WebSocket. It stays open, and every message is
one small frame. Each `http.request` opens a connection of its own.

Measured on one Linux machine with a local service that echoes at once and
callbacks that do little, one resource, the rates and `open` at their
highest. The time is from the script's call to its callback:

| | A second | Half within | 99 in 100 within | Of the script thread |
| --- | --- | --- | --- | --- |
| Messages on one WebSocket | 1000 | 0.5 ms | 0.9 ms | 1 % |
| | 5000 | 1.2 ms | 2.4 ms | 4 % |
| | 20000 | 3.7 ms | 8 ms | 14 % |
| Requests | 1000 | 0.9 ms | 1.4 ms | 2 % |
| | 2000 | 1.6 ms | 2.5 ms | 3 % |
| | 5000 | 3.9 ms | 6.7 ms | 7 % |

Everything came back, and nothing was refused. With the defaults (16 open),
1000 requests a second started 20 at a time all came back too, half within
0.9 ms and 99 in 100 within 2 ms: those over 16 waited in line for that
long. With 200 players' games connected and moving, 1000 a second took 0.4
ms (messages) and 0.9 ms (requests) for half, 3 ms and 7 ms for 99 in 100.

With more resources at once, each kept its part. Next to a resource with
20000 messages a second, another one's 1000 requests a second took 1.5 ms
for half and 2.4 ms for 99 in 100. Next to two resources whose callbacks
wanted four times the time there is for callbacks, a third with 50 messages
a second still had each within 2.6 ms, and the two busy ones fell behind by
the same amount.

These are one machine's numbers, not a promise: a service that takes longer,
or callbacks that do more, lower them. Not measured on Windows.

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
