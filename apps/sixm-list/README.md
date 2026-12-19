# sixm-list: the server browser

Live at **https://sixm-servers.vercel.app** (Vercel project `sixm-servers`, Upstash Redis for the
listings). `sixm-server --list` and the game use it by default. A change to this folder on `main`
goes live by itself once the server list tests pass (`.github/workflows/site.yml`): the new version is
checked on its own address first, and the live site is only replaced if it answers. A failed check leaves
the live site as it was; `vercel rollback` goes back. By hand: `vercel deploy --prod` from this folder.
`.env.local` here holds the project's tokens: never commit or show it.

The FasterMP website: servers list themselves here and players find and join them, plus the API
both use. It is a Next.js app (App Router, static pages):

- `/`: the landing page, with live numbers and the busiest servers.
- `/servers`: the server browser. `/index.html` and `/welcome.html` redirect to these.
- `/docs`: playing, hosting and the scripting reference. The functions and events come from
  `app/docs/scripting/reference.js`, which also feeds the searchable index at
  `/docs/scripting/functions`; keep it in step with `docs/modding/reference.md`.
- `routes/heartbeat.js`, `routes/servers.js` and `routes/fluxer.js`: the API handlers (Web
  `Request`/`Response`), served by `app/api/[name]/route.js` and `app/api/fluxer/route.js`.
  `lib/`: checks and storage.

The site doesn't name the game it runs on or any other trademark; keep it that way.

## How it works

- A server started with `sixm-server --list <site> --name "..."` sends a heartbeat every 90 s:
  its name, description, tags, players, max players, port, protocol and certificate fingerprint,
  signed (Ed25519) with the server's own key (`sixm-server.key`). Only that key can change its
  listing. While Redis sync is paused, copies can display rows for 6 minutes from the original
  heartbeat instead of 3. On Vercel production, the first list GET per minute in this state
  tries the deployment's own public list (VERCEL_PROJECT_PRODUCTION_URL, 400 ms, 1 MiB).
  This is best effort: it may reach the same copy. Preview, local and unconfigured hosts
  do not fetch. Display hints confer no ownership and are discarded on successful sync.
  Normally a server is dropped 3 minutes after its last heartbeat, or at once when it stops
  (`gone`). A server sends up to 256 names. When the roster is shortened, `player_count`
  gives the total, bounded by the names shown and `max_players`. Without that field,
  clients count the names as before.
- A server is listed at the address its heartbeats come from, unless it gives
  `--public host[:port]` (a tunnel's address, such as playit.gg's).
- `GET /api/servers` returns the list (cached 5 s at the edge). The page reads it every 15 s.
- A server may have an icon (`list.icon` in its `server.toml`): see [Server icons](#server-icons).
- **Join** opens `sixm://join/<host:port>?fp=<fingerprint>`. With `sixm-server links install`
  done once (Windows, this user only), that runs `sixm-server open <link>`, which checks the link
  strictly and sends `mod sixm join <host:port> <fingerprint>` to the running game. **Copy** puts
  that command on the clipboard instead.
- The game checks the server's certificate against the listed fingerprint on every connection to
  it, so a listing can't send players to a server that stands in for another. A server keeps its
  certificate (`sixm-server.cert`) so the fingerprint stays the same across restarts.
- Limits: one heartbeat per server every 10 s (`HEARTBEAT_MIN_INTERVAL_SECS`), heartbeats timed
  within 5 minutes of the list's clock, a replayed heartbeat is refused; 32 KiB heartbeat body cap
  (`MAX_BODY_BYTES`), per-IP token-bucket rate limits (`HEARTBEAT_RATE_PER_MIN`, `HEARTBEAT_BURST`,
  `LIST_RATE_PER_MIN`, `LIST_BURST`; icons `ICON_RATE_PER_MIN`, `ICON_BURST`, 600 a minute and 300 at
  once by default, so a page of icons comes in one go), at most 20 active servers per IP (`MAX_SERVERS_PER_IP`) and
  2,000 globally (`MAX_SERVERS`); client IP is taken from Vercel's headers or the rightmost
  untrusted `X-Forwarded-For` hop (`TRUSTED_PROXY`); names up to 48 characters, descriptions up to
  300, 8 tags, 256 player names. All text a server sends is shown as text, never as markup.

## Server icons

A host can give a server a picture, to show instead of the initials tile (the list keeps and
serves it, and the F8 browser draws it; the site doesn't yet): a still PNG, square, at
most 256×256 and 16 KiB (`ICON_MOST`); 128×128 is what hosts are told to make
(`docs/hosting/server-toml.md`, "Server icon"), since the F8 page draws it at most 44 px wide. A game hands an icon to the F8 page in a message of its own
(at most 32 KiB, base64 included), hence the small cap.

- **The heartbeat** names it by its SHA-256 (`icon`, 64 lower-case hex digits, in the signed
  payload). A value that isn't a hash is dropped; the listing is still taken. When the instance
  doesn't know that the database has the icon, the answer says `"icon": "send"`.
- **`POST /api/icon`** (body: the PNG, `Content-Type: image/png`): the server gives it. The list
  checks it again (`lib/icons.js`, the same rules as `larp_net::list::icon::check`), hashes it, and
  takes it only if a listed server names that hash, so nobody can keep other pictures here (409
  otherwise; the server tries again on its next heartbeat). Rate limited per IP like the list.
- **`GET /api/icon?h=<sha256>`**: the PNG, `Cache-Control: public, max-age=31536000, immutable`
  (the bytes never change for a hash), `nosniff`, a `sandbox` CSP. 404 for one the list hasn't got
  (kept a minute at the edge), 400 for anything that isn't a hash.
- **`/api/servers`** rows carry `icon` (the hash) when the server has one. Clients build the URL
  from it and check that the bytes they get hash to it.
- **Storage:** the same Upstash database, one key per icon (`sixm:icon:<hash>`, base64, kept
  7 days from when it was last given). An instance keeps up to 512 in memory. Giving one is one
  command; reading one this instance hasn't is one more, and the edge keeps what it served, so
  most reads never reach the function. An instance trusts the database has an icon for a day,
  then asks the server for it again, which renews it, so a server listed for weeks keeps it.
  An icon command that fails pauses icons only (`ICON_PAUSE_MS`, 15 minutes), never the
  listings' sync; icons also wait out the sync's pause. Meanwhile icons are kept and served from
  the instance's memory.
- **Hiding one:** put its hash in `moderation.json`'s `blocked_icons` (see Moderation) and
  redeploy. Its servers stay listed, without `icon`, so games and the site show their initials;
  `/api/icon` answers 404 for it and refuses it as an upload. To hide one server's icon instead,
  whatever its picture, use a rule with `"set": { "icon": "" }`. The list takes and serves an
  icon only for a server it shows with it: not one a rule blocks or hides the icon of. A deploy empties Vercel's edge, so the edge's
  copy goes too. A game that fetched it already keeps it until it restarts. Taking the hash out
  shows the icon again; the host does nothing.
- **Older servers and games:** an older server sends no `icon` and never reads `"icon"` in the
  answer. Older games ignore the field. An older list drops it from the listing, as it does any
  field it doesn't know.

## Moderation

`moderation.json` (checked by `lib/moderation.js`) is where maintainers keep servers off the list
or change how a listing shows. It only affects the list: a blocked server still runs, and players
who have its address can still join it directly. Edit it in a pull request; it takes effect when
the site is redeployed, on the next read of the list (no need to wait for heartbeats).

```json
{
  "blocked_ips": ["192.0.2.10", "198.51.100.0/24"],
  "blocked_icons": ["<icon SHA-256, 64 hex digits>"],
  "rules": [
    { "match": { "key": "<server key, 64 hex digits>" }, "block": true, "note": "why, for maintainers" },
    { "match": { "host": "*.example.net" }, "block": true },
    { "match": { "name": "/free\\s*money/" }, "block": true },
    { "match": { "description": "http" }, "set": { "description": "" } },
    { "match": { "ip": "203.0.113.7", "name": "brawl" }, "set": { "name": "Beach brawl", "tags": ["fight"] } }
  ]
}
```

- `blocked_ips`: IPs or CIDR ranges (v4 or v6). Short for a rule `{ "match": { "ip": ... }, "block": true }`.
- `blocked_icons`: server icons not to show, by SHA-256 (the hash in `/api/icon?h=...` and in a
  row's `icon`). Their servers stay listed, with their initials (see Server icons).
- `match` takes one or more of these, and a rule applies when all of them hold. Each takes one
  value or a list of values (any of them).
  - `ip`: IP or range. Matches the address the heartbeats come from, and the listed address
    (`--public`, or the host in `join`) when that is an IP. The sending address is never part
    of the stored listing: the store keeps it apart, as the listing's owner (the same record
    the per-IP limits use), so no version of `/api/servers` can show it.
  - `key`: the server's public key (the `key` in `/api/servers`). It stays the same across
    addresses until the host makes a new `sixm-server.key`.
  - `host`: the listed host name (`--public`). `example.net` matches that name only;
    `*.example.net` matches it and every name under it. Trailing dots are ignored.
  - `name`, `description`, `tag`: text. A plain value matches anywhere in the text, ignoring
    case; `/regex/flags` (flags `i`, `m`, `s`, `u`; any other is a mistake, reported like one)
    is a regular expression. Both see the text
    in one form (NFKC), with hidden characters removed, spaces collapsed and in lower case, so
    look-alike letters and zero-width spaces don't get around a rule.
- `"block": true`: the server's heartbeats are refused with 403 and
  `{"error":"this server is not accepted on this list"}`, whatever the rule, so a host can't
  find out which rule it hit. It is also hidden at once if it was listed. A sixm-server of any
  version prints this as `not listed: the list said 403 Forbidden: ...` and keeps trying every
  30 s, which the per-IP limits cover.
- `"set"`: show another `name` (1-48), `description` (0-300, `""` removes it) or `tags` (up to 8),
  or hide the server's icon (`"icon": ""`, the only value: a rule never gives a server another
  picture).
  What the host sent is kept; removing the rule shows it again. When several rules match, later
  ones win per field; a block wins over any `set`.
- `note`: for maintainers, never sent.
- A wrong entry is skipped and logged (`moderation.json: ... (skipped)`), and the rest still
  apply. A rule with any wrong part (an unknown field, a bad value) is skipped whole, never half
  applied. `npm test` fails while the file has one.
- Only documentation addresses (192.0.2.x, 198.51.100.x, 203.0.113.x, 2001:db8::/32) in examples,
  tests and pull request text.

What this can't do: an IP block is only as good as the address. A blocked host can list again from
a new address (a dynamic IP, a VPN or a relay), and a tunnel's address (playit.gg and others) is
shared by many hosts, so blocking it blocks them all. Blocking by `key` survives a new address
until the host makes a new key; a name rule survives both until they change the name. The address
is the one Vercel saw (`x-vercel-forwarded-for`); a self-hosted list behind another proxy needs
`TRUSTED_PROXY` set right, or every listing looks like the proxy.

## Fluxer sign-in

`POST /api/fluxer` finishes a game's Fluxer sign-in (`lib/fluxer.js`). The game signs in in the
player's browser (OAuth2 with PKCE, Fluxer sends the code back to `http://127.0.0.1:5368x/fluxer`
on the player's PC) and posts `{ code, verifier, redirect_uri, key, signature }`, signed with its
FasterMP key. The list swaps the code for a token with the application's secret, reads the account,
revokes the token at once, and answers `{ pass: { data, signature } }`: the account and the
game's key, signed with the list's pass key. Game servers check passes against that key's public
half (`larp_net::fluxer::ISSUER`) and need no secret. At most 6 sign-ins a minute per IP.
`GET /api/fluxer` says whether it is set up, and the pass key's public half.

Both secrets are only in the Vercel project's environment variables, never in a file here:

- `SIXM_FLUXER_CLIENT_SECRET`: the Fluxer application's secret (application
  1581318667008737280).
- `SIXM_FLUXER_PASS_KEY`: the pass key (Ed25519, PKCS#8 DER, base64). Its public half must be
  `ISSUER` in `crates/larp-net/src/fluxer.rs`; a new key means a new FasterMP release, and passes
  signed with the old one stop working.

The Fluxer application has the redirect URIs `http://127.0.0.1:53682/fluxer`,
`http://127.0.0.1:53683/fluxer` and `http://127.0.0.1:53684/fluxer` registered.

## Run it locally

```
npm ci
node dev.js            # http://127.0.0.1:3000, the site and the API, listings in memory
npm test               # the API's tests
npm run build          # what Vercel runs
```

In the game: `mod sixm site http://127.0.0.1:3000`, `mod sixm servers`, `mod sixm join 1`.


The listings are answered from the function's memory (`app/api/[name]/route.js` serves both
`/api/servers` and `/api/heartbeat`, so that they share it). Rate limits are per instance. Active listing and per-address
caps are enforced locally and again at the shared copy. Run the same limits on every instance.
An instance copies to and from the database at most every 150 seconds (`SYNC_EVERY_MS`), on
the first request after that; one with no requests doesn't copy. A goodbye copies at once, but
an instance forces at most one such copy a minute (`GOODBYE_EVERY_MS`); other goodbyes wait for
the next regular copy. Each copy uses one EVAL with HGETALL and batched changes (internal
commands also count). This keeps about 20 instances inside the free plan's 500,000 commands a
month; at once a minute they used it up.

The price is a staler list. A new server or a goodbye reaches the other instances up to 300
seconds later (its instance copies, then each other instance reads), and a player count can lag
that long too. A server stays listed for 540 seconds after its last heartbeat (`KEEP_FOR`). That
is long enough that one lost heartbeat never hides a live server: the next one comes 180
seconds after the last (plus up to 60 seconds late), then takes up to 300 seconds to reach every
instance. A server that stops without a goodbye (a crash) stays on the list for up to nine
minutes. Goodbyes stay for ten minutes, longer than any listing, so a stale instance can't bring
a server back. The hash holds at most MAX_SERVERS plus the larger of 2000 or
MAX_SERVERS records, including goodbyes; at capacity, new keys wait for expiry.

With MongoDB Atlas (`MONGODB_URI`) the same copy runs every 10 seconds instead (`lib/mongo.js`):
Atlas has no monthly allowance to save, so instances agree within seconds. There each listing is
a document of its own, and a copy is one transaction: read them all, merge, write what changed and
a marker document every writer touches, so two instances writing at once can't both commit (the
loser runs again on the newer rows). Icons are documents Atlas deletes when they run out (and each
instance deletes run-out ones hourly, in case the expiry index couldn't be made).

This is best effort while the database refuses requests: each instance uses its own memory and
waits 15 minutes (1 minute with Atlas) before trying again. Different instances may show different lists. An instance
stopping before a copy can lose a heartbeat; the next normally comes in 90 seconds.

## Deploy to Vercel

1. Create a Vercel project from this folder (`apps/sixm-list` as the root directory), or run
   `vercel deploy` here. `vercel.json` sets the framework to Next.js, which builds with
   `npm run build`; the API routes become functions.
2. Add a database. Either:
   - **MongoDB Atlas** (what the public list uses): a cluster in the same region as the project's
     functions (Vercel's `iad1` is AWS `us-east-1`), a database user that can read and write, the
     IP access list open to `0.0.0.0/0` (Vercel has no fixed addresses), and its `mongodb+srv://`
     connection string as the project's `MONGODB_URI` (`vercel env add MONGODB_URI production`).
     The data goes in the database `fastermp`. It is used whenever `MONGODB_URI` is set.
   - **Upstash for Redis** (free plan), from the project's **Storage** tab. It sets
     `KV_REST_API_URL` and `KV_REST_API_TOKEN` (or the `UPSTASH_REDIS_REST_*` pair); either works.

   Without either the list lives in memory, which Vercel doesn't share between requests, so
   listings come and go.
3. Redeploy, then check `https://<project>.vercel.app/api/servers` says `"store":"mongo"` (Atlas)
   or `"store":"synced"` (Upstash).
4. Hosts list there with `sixm-server --list https://<project>.vercel.app ...`; players set
   `mod sixm site https://<project>.vercel.app` once.

## Hosting a public server (the way the first one runs)

1. Install the playit.gg agent (`winget install DevelopedMethods.playit`), claim it with
   `playit setup`, and make a free **UDP** tunnel ("Other software") to local port 30120.
2. `sixm-server --list --public <tunnel address:port> --name "..." --description "..." --tags a,b`.
   Players see the tunnel's address, not the host's.

## Not here yet

- Getting through home routers without port forwarding (UDP hole punching and a relay): that
  needs a machine that speaks UDP, not Vercel. Until then a host forwards UDP to their server's
  port, or uses a UDP tunnel such as playit.gg with `--public`.
- Ping in the browser (browsers can't send UDP); the game could measure it.
