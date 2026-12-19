// Portions ported from GotTwoApples (https://github.com/TideOPL/GotTwoApples), master/src, by TideOPL, GPL-3.0-or-later.
// Where listings and rate-limit buckets live. A real deployment answers from
// memory and copies its listings to and from a shared database now and then
// (`createSyncedStore`), so its copies agree: MongoDB Atlas when MONGODB_URI is
// set (lib/mongo.js, every 10 s), else Upstash Redis over its REST API when the
// deployment has it (every minute: the free plan allows 500,000 commands a
// month), else memory alone (for `node dev.js`).

import { readLimits, DEFAULT_MAX_SERVERS, DEFAULT_MAX_SERVERS_PER_IP, TOKEN_UNITS, refillUnitsPerMs } from "./limits.js";

import { deploymentSeed, publicHints } from "./seed.js";
import { ICON_KEEP_FOR } from "./icons.js";

import { createMongoBackend } from "./mongo.js";

const URL_ = process.env.UPSTASH_REDIS_REST_URL || process.env.KV_REST_API_URL;
const MONGODB_URI = process.env.MONGODB_URI;
const TOKEN = process.env.UPSTASH_REDIS_REST_TOKEN || process.env.KV_REST_API_TOKEN;

const DEFAULT_PREFIX = "sixm:";

const MAX_TRACKED_IPS = 65_536;
const STALE_BUCKET_MS = 300_000;
/** Icons an instance keeps in memory (16 KiB each at most: 8 MiB). */
export const ICONS_KEPT = 512;
/**
 * How long an instance trusts that the database has an icon it gave it. Past
 * this the server is asked for it again, which renews the database's copy
 * (ICON_KEEP_FOR), so a server listed for weeks keeps its icon.
 */
export const ICON_KNOWN_MS = 24 * 3600_000;
/**
 * After an icon read or write fails, icons leave the database alone this
 * long. Icons only: the listings' sync keeps its own pause, so a failing
 * icon never stops new servers and departures reaching other instances.
 */
export const ICON_PAUSE_MS = 15 * 60_000;

/** Icons by hash, the oldest dropped first past `most`. */
function iconCache(most = ICONS_KEPT) {
  const icons = new Map();
  return {
    get: (hash) => icons.get(hash) ?? null,
    set(hash, entry) {
      icons.delete(hash);
      icons.set(hash, entry);
      while (icons.size > most) icons.delete(icons.keys().next().value);
    },
  };
}

/**
 * Atomic per-IP token bucket in Redis (Lua 5.1).
 * KEYS[1]: bucket key
 * ARGV: [now_ms, capacity_units, refill_units_per_ms, ttl_secs, token_units]
 * Returns {1, 0} if allowed, or {0, retry_after_secs} if limited.
 */
export const TOKEN_BUCKET_LUA = `
local now_ms = tonumber(ARGV[1])
local cap = tonumber(ARGV[2])
local rate = tonumber(ARGV[3])
local ttl = tonumber(ARGV[4])
local unit = tonumber(ARGV[5])

local tokens = cap
local last_ms = now_ms

local cur = redis.call('GET', KEYS[1])
if cur then
  local sep = string.find(cur, ':', 1, true)
  if sep then
    local t = tonumber(string.sub(cur, 1, sep - 1))
    local ts = tonumber(string.sub(cur, sep + 1))
    if t and ts then
      tokens = t
      last_ms = ts
    end
  end
end

local elapsed = now_ms - last_ms
if elapsed > 0 then
  local max_elapsed = math.ceil(cap / rate)
  if elapsed > max_elapsed then
    elapsed = max_elapsed
  end
  tokens = tokens + elapsed * rate
  if tokens > cap then
    tokens = cap
  end
  last_ms = now_ms
end

if tokens >= unit then
  tokens = tokens - unit
  redis.call('SET', KEYS[1], string.format('%.0f:%.0f', tokens, last_ms), 'EX', ttl)
  return {1, 0}
end

redis.call('SET', KEYS[1], string.format('%.0f:%.0f', tokens, last_ms), 'EX', ttl)
local deficit = unit - tokens
local wait_ms = math.ceil(deficit / rate)
local retry_after = math.ceil(wait_ms / 1000)
if retry_after < 1 then
  retry_after = 1
end
return {0, retry_after}
`.trim();

/**
 * Atomic server upsert with timestamp/interval validation, owner tracking,
 * and per-IP / global active-server caps in Redis (Lua 5.1).
 * KEYS: [srv_key, keys_set, owner_key, (optional ip_set)]
 * ARGV: [key, json_val, ttl_secs, max_servers, max_per_ip, entry_prefix, ip_prefix, owner_ip, beat_time, now_sec, min_interval, now_ms]
 *
 * `<keys_set>:exp` is a sorted set of each listing's expiry time (ms). At the
 * global cap only listings already past it are checked and dropped (at most
 * 512 a call), instead of every member of `keys_set`. Members written before
 * the index existed are indexed (or dropped if gone) a bounded batch per call,
 * resuming from `<keys_set>:exp:scan`; a larger batch runs at the cap.
 * Returns:
 *   {1, 'ok'}               stored
 *   {0, 'old'}              beat_time <= previous entry's time
 *   {0, 'interval', retry}  now_sec - previous entry's seen < min_interval
 *   {0, 'ip'}               per-IP active server cap reached
 *   {0, 'global'}           global active server cap reached
 */
export const PUT_SERVER_LUA = `
local key = ARGV[1]
local val = ARGV[2]
local ttl = tonumber(ARGV[3])
local max_servers = tonumber(ARGV[4])
local max_per_ip = tonumber(ARGV[5])
local entry_prefix = ARGV[6]
local ip_prefix = ARGV[7]
local owner_ip = ARGV[8]
local beat_time = tonumber(ARGV[9])
local now_sec = tonumber(ARGV[10])
local min_interval = tonumber(ARGV[11]) or 0
local now_ms = tonumber(ARGV[12])
local exp_key = KEYS[2] .. ':exp'

local cur_val = redis.call('GET', KEYS[1])
local existing = cur_val ~= false

if existing and (beat_time or (min_interval > 0 and now_sec)) then
  local ok, prev = pcall(cjson.decode, cur_val)
  if ok and type(prev) == 'table' then
    if beat_time and type(prev.time) == 'number' and beat_time <= prev.time then
      return {0, 'old'}
    end
    if min_interval > 0 and now_sec and type(prev.seen) == 'number' then
      local delta = now_sec - prev.seen
      if delta < min_interval then
        local retry = math.ceil(min_interval - delta)
        if retry < 1 then
          retry = 1
        end
        return {0, 'interval', retry}
      end
    end
  end
end

local old_owner = redis.call('GET', KEYS[3])
if not old_owner or old_owner == '' then
  old_owner = nil
end

local has_ip = owner_ip ~= nil and owner_ip ~= ''
local ip_key = nil
if has_ip then
  ip_key = KEYS[4] or (ip_prefix .. owner_ip)
end

-- The owner keys share KEYS[3]'s prefix.
local owner_prefix = string.sub(KEYS[3], 1, #KEYS[3] - #key)

-- Counts the set's live members and drops the rest. For a per-IP set
-- (set_ip given) a member only counts while that IP still owns it: the set
-- outlives its listings by a minute, so a listing that expired here and came
-- back from another address must not count against this one.
local function prune_and_count(set_key, set_ip)
  local members = redis.call('SMEMBERS', set_key)
  local live = 0
  for _, m in ipairs(members) do
    local keep = redis.call('EXISTS', entry_prefix .. m) == 1
    if keep and set_ip ~= nil then
      keep = redis.call('GET', owner_prefix .. m) == set_ip
    end
    if keep then
      live = live + 1
    else
      redis.call('SREM', set_key, m)
    end
  end
  return live
end

local same_ip = existing and has_ip and (old_owner == owner_ip or redis.call('SISMEMBER', ip_key, key) == 1)

if ip_key ~= nil and not same_ip then
  local ip_count = redis.call('SCARD', ip_key)
  if ip_count >= max_per_ip then
    ip_count = prune_and_count(ip_key, owner_ip)
  end
  if ip_count >= max_per_ip then
    return {0, 'ip'}
  end
end

-- Drops listings the expiry index says are over (and EXISTS confirms), then
-- counts what is left: work in proportion to what expired, not to the cap.
local function prune_expired(set_key)
  if now_ms then
    local due = redis.call('ZRANGEBYSCORE', exp_key, '-inf', now_ms, 'LIMIT', 0, 512)
    for _, m in ipairs(due) do
      if redis.call('EXISTS', entry_prefix .. m) == 0 then
        redis.call('SREM', set_key, m)
        redis.call('ZREM', exp_key, m)
      end
    end
  end
  return redis.call('SCARD', set_key)
end

-- A keys set written before the expiry index existed has members the index
-- does not know, so prune_expired cannot see them expire. Each call walks a
-- bounded part of the set (resuming where the last call stopped), indexes
-- live listings at their real remaining time and drops gone ones, until a
-- full pass finds nothing left to do; that pass is not repeated for an hour.
local scan_key = exp_key .. ':scan'
local done_key = exp_key .. ':done'
local function reconcile(budget, below)
  if not now_ms or redis.call('GET', done_key) then
    return
  end
  local cursor = redis.call('GET', scan_key) or '0'
  local seen = 0
  repeat
    local page = redis.call('SSCAN', KEYS[2], cursor, 'COUNT', 64)
    cursor = page[1]
    for _, m in ipairs(page[2]) do
      seen = seen + 1
      if not redis.call('ZSCORE', exp_key, m) then
        local left = redis.call('PTTL', entry_prefix .. m)
        if left == -2 then
          redis.call('SREM', KEYS[2], m)
        else
          if left < 0 then
            left = ttl * 1000
          end
          redis.call('ZADD', exp_key, now_ms + left, m)
        end
      end
    end
  until cursor == '0' or seen >= budget or (below and redis.call('SCARD', KEYS[2]) < below)
  if cursor == '0' then
    redis.call('DEL', scan_key)
    redis.call('SET', done_key, '1', 'EX', 3600)
  else
    redis.call('SET', scan_key, cursor)
  end
end

reconcile(64, nil)

if not existing then
  local g_count = redis.call('SCARD', KEYS[2])
  if g_count >= max_servers then
    g_count = prune_expired(KEYS[2])
  end
  if g_count >= max_servers then
    -- At the cap, spend more on the old members, stopping once one frees.
    reconcile(512, max_servers)
    g_count = redis.call('SCARD', KEYS[2])
  end
  if g_count >= max_servers then
    return {0, 'global'}
  end
end

redis.call('SET', KEYS[1], val, 'EX', ttl)
redis.call('SADD', KEYS[2], key)
if now_ms then
  redis.call('ZADD', exp_key, now_ms + ttl * 1000, key)
end
if old_owner ~= nil and old_owner ~= owner_ip then
  redis.call('SREM', ip_prefix .. old_owner, key)
end
if has_ip then
  redis.call('SET', KEYS[3], owner_ip, 'EX', ttl)
  redis.call('SADD', ip_key, key)
  redis.call('EXPIRE', ip_key, ttl + 60)
else
  redis.call('DEL', KEYS[3])
end
return {1, 'ok'}
`.trim();

/**
 * Atomic server removal in Redis (Lua 5.1).
 * Reads `sixm:owner:<key>` inside the script so the listing is always removed
 * from its current per-IP set even across concurrent address changes.
 * Optionally rejects stale removals when `beat_time <= previous entry's time`.
 * KEYS: [srv_key, keys_set, owner_key]
 * ARGV: [key, ip_prefix, beat_time]
 * Returns {1, 'ok'} if removed, or {0, 'old'} if beat_time <= previous entry's time.
 */
export const REMOVE_SERVER_LUA = `
local key = ARGV[1]
local ip_prefix = ARGV[2]
local beat_time = tonumber(ARGV[3])

if beat_time then
  local cur_val = redis.call('GET', KEYS[1])
  if cur_val then
    local ok, prev = pcall(cjson.decode, cur_val)
    if ok and type(prev) == 'table' and type(prev.time) == 'number' and beat_time <= prev.time then
      return {0, 'old'}
    end
  end
end

local old_owner = redis.call('GET', KEYS[3])
redis.call('DEL', KEYS[1], KEYS[3])
redis.call('SREM', KEYS[2], key)
redis.call('ZREM', KEYS[2] .. ':exp', key)
if old_owner and old_owner ~= '' then
  redis.call('SREM', ip_prefix .. old_owner, key)
end
return {1, 'ok'}
`.trim();

/**
 * Atomic stale-member cleanup for `sixm:keys` in Redis (Lua 5.1).
 * Rechecks EXISTS for each candidate before SREM so a listing renewed between
 * MGET and cleanup is never dropped.
 * KEYS: [keys_set]
 * ARGV: [entry_prefix, candidate_key_1, ...]
 * Returns the number of stale keys removed.
 */
export const PRUNE_KEYS_LUA = `
local prefix = ARGV[1]
local removed = 0
for i = 2, #ARGV do
  local k = ARGV[i]
  if redis.call('EXISTS', prefix .. k) == 0 then
    removed = removed + redis.call('SREM', KEYS[1], k)
    redis.call('ZREM', KEYS[1] .. ':exp', k)
  end
end
return removed
`.trim();

/** In-memory store (used by `dev.js` and tests). */
export function createMemoryStore({ now = () => Date.now() } = {}) {
  // key -> { value, owner, until (ms) }
  const servers = new Map();
  // `${bucket}:${ip}` -> { tokenUnits, lastRefillMs }
  const buckets = new Map();
  // hash -> { png, until (ms) }
  const icons = iconCache();

  function purgeExpired(nowMs) {
    for (const [k, m] of servers) {
      if (m.until <= nowMs) servers.delete(k);
    }
  }

  return {
    kind: "memory",
    now,

    async get(key) {
      const m = servers.get(key);
      if (!m) return null;
      if (m.until <= now()) {
        servers.delete(key);
        return null;
      }
      return m.value;
    },

    async put(key, value, seconds, opts = {}) {
      const nowMs = now();
      purgeExpired(nowMs);
      const existing = servers.get(key);
      if (existing) {
        if (Number.isInteger(opts.beatTime) && typeof existing.value?.time === "number" && opts.beatTime <= existing.value.time) {
          return { ok: false, reason: "old" };
        }
        if (opts.minInterval > 0 && Number.isInteger(opts.nowSec) && typeof existing.value?.seen === "number") {
          const delta = opts.nowSec - existing.value.seen;
          if (delta < opts.minInterval) {
            return { ok: false, reason: "interval", retryAfter: Math.max(1, Math.ceil(opts.minInterval - delta)) };
          }
        }
      }
      const ownerIp = opts.ownerIp || "";
      const maxServers = opts.maxServers ?? DEFAULT_MAX_SERVERS;
      const maxServersPerIp = opts.maxServersPerIp ?? DEFAULT_MAX_SERVERS_PER_IP;

      if (ownerIp && (!existing || existing.owner !== ownerIp)) {
        let countForIp = 0;
        for (const m of servers.values()) {
          if (m.owner === ownerIp) countForIp++;
        }
        if (countForIp >= maxServersPerIp) return { ok: false, reason: "ip" };
      }

      if (!existing && servers.size >= maxServers) {
        return { ok: false, reason: "global" };
      }

      servers.set(key, { value, owner: ownerIp, until: nowMs + seconds * 1000 });
      return { ok: true };
    },

    async remove(key, opts = {}) {
      const m = servers.get(key);
      if (m && m.until > now() && Number.isInteger(opts?.beatTime) && typeof m.value?.time === "number" && opts.beatTime <= m.value.time) {
        return { ok: false, reason: "old" };
      }
      servers.delete(key);
      return { ok: true };
    },

    async hasIcon(hash) {
      return (icons.get(hash)?.until ?? 0) > now();
    },

    async putIcon(hash, png) {
      icons.set(hash, { png, until: now() + ICON_KEEP_FOR * 1000 });
      return { ok: true };
    },

    // `stored: false`: only what is in memory, never the database. Here
    // memory is all there is.
    async getIcon(hash, _opts) {
      const m = icons.get(hash);
      return m && m.until > now() ? m.png : null;
    },

    clearRecords() { servers.clear(); },
    size() { purgeExpired(now()); return servers.size; },

    /** The whole record of `key`, as `merge` takes it. */
    record(key) {
      const m = servers.get(key);
      return m && m.until > now() ? { ...m } : null;
    },

    /** Takes another instance's record unless ours is as new. */
    merge(key, m) {
      if (typeof m?.value?.time !== "number" || m.value.key !== key || !(m.until > now())) return;
      const ours = servers.get(key);
      if (ours && ours.value.time >= m.value.time) return;
      servers.set(key, { value: m.value, owner: String(m.owner || ""), until: m.until });
    },

    async all() {
      const nowMs = now();
      const out = [];
      for (const [k, m] of servers) {
        if (m.until > nowMs) out.push(m.value);
        else servers.delete(k);
      }
      return out;
    },

    /** Key -> the address its heartbeats come from, kept apart from the listing. */
    async owners() {
      const nowMs = now();
      const out = new Map();
      for (const [k, m] of servers) if (m.until > nowMs && m.owner) out.set(k, m.owner);
      return out;
    },

    async takeToken(bucket, ip, ratePerMin, burst) {
      if (!ip) return { ok: true };
      const nowMs = now();
      const bKey = `${bucket}:${ip}`;
      const cap = Math.max(1, Math.floor(burst)) * TOKEN_UNITS;
      const rate = refillUnitsPerMs(ratePerMin);

      if (!buckets.has(bKey) && buckets.size >= MAX_TRACKED_IPS) {
        for (const [k, b] of buckets) {
          if (nowMs - b.lastRefillMs >= STALE_BUCKET_MS) buckets.delete(k);
        }
        if (buckets.size >= MAX_TRACKED_IPS) {
          let oldestKey = null;
          let oldestMs = Infinity;
          for (const [k, b] of buckets) {
            if (b.lastRefillMs < oldestMs) {
              oldestMs = b.lastRefillMs;
              oldestKey = k;
            }
          }
          if (oldestKey !== null) buckets.delete(oldestKey);
        }
      }

      let b = buckets.get(bKey);
      if (!b) {
        b = { tokenUnits: cap, lastRefillMs: nowMs };
        buckets.set(bKey, b);
      }

      const elapsed = nowMs - b.lastRefillMs;
      if (elapsed > 0) {
        const maxElapsed = Math.ceil(cap / rate);
        const clamped = Math.min(elapsed, maxElapsed);
        b.tokenUnits = Math.min(cap, b.tokenUnits + clamped * rate);
        b.lastRefillMs = nowMs;
      }

      if (b.tokenUnits >= TOKEN_UNITS) {
        b.tokenUnits -= TOKEN_UNITS;
        return { ok: true };
      }

      const deficit = TOKEN_UNITS - b.tokenUnits;
      const waitMs = Math.ceil(deficit / rate);
      return { ok: false, retryAfter: Math.max(1, Math.ceil(waitMs / 1000)) };
    },
  };
}

/** Upstash Redis REST store (atomic Lua scripts across serverless instances). */
export function createUpstashStore({ url, token, fetchImpl = fetch, now = () => Date.now(), prefix = DEFAULT_PREFIX }) {
  const baseUrl = url.replace(/\/+$/, "");
  const keysSet = `${prefix}keys`;
  const entryPrefix = `${prefix}srv:`;
  const ownerPrefix = `${prefix}owner:`;
  const ipPrefix = `${prefix}ip:`;
  const entry = (key) => `${entryPrefix}${key}`;
  const ownerKey = (key) => `${ownerPrefix}${key}`;
  const ipSet = (ip) => `${ipPrefix}${ip}`;
  const rateKey = (bucket, ip) => `${prefix}rl:${bucket}:${ip}`;
  const iconKey = (hash) => `${prefix}icon:${hash}`;

  async function redis(commands) {
    const r = await fetchImpl(`${baseUrl}/pipeline`, {
      method: "POST",
      headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json" },
      body: JSON.stringify(commands),
    });
    if (!r.ok) throw new Error(`database: ${r.status}`);
    const out = await r.json();
    for (const o of out) if (o.error) throw new Error(`database: ${o.error}`);
    return out.map((o) => o.result);
  }

  return {
    kind: "upstash",
    now,

    async get(key) {
      const [v] = await redis([["GET", entry(key)]]);
      return v ? JSON.parse(v) : null;
    },

    async put(key, value, seconds, opts = {}) {
      const ownerIp = opts.ownerIp || "";
      const maxServers = opts.maxServers ?? DEFAULT_MAX_SERVERS;
      const maxServersPerIp = opts.maxServersPerIp ?? DEFAULT_MAX_SERVERS_PER_IP;
      const beatTime = Number.isInteger(opts.beatTime) ? String(opts.beatTime) : "";
      const nowSec = Number.isInteger(opts.nowSec) ? String(opts.nowSec) : "";
      const minInterval = Number.isInteger(opts.minInterval) && opts.minInterval > 0 ? opts.minInterval : 0;

      const keys = [entry(key), keysSet, ownerKey(key)];
      if (ownerIp) keys.push(ipSet(ownerIp));

      const [res] = await redis([[
        "EVAL",
        PUT_SERVER_LUA,
        String(keys.length),
        ...keys,
        key,
        JSON.stringify(value),
        String(seconds),
        String(maxServers),
        String(maxServersPerIp),
        entryPrefix,
        ipPrefix,
        ownerIp,
        beatTime,
        nowSec,
        String(minInterval),
        String(now()),
      ]]);
      if (Array.isArray(res) && Number(res[0]) === 1) return { ok: true };
      const reason = res?.[1] || "global";
      if (reason === "interval") {
        return { ok: false, reason, retryAfter: Math.max(1, Number(res?.[2]) || 1) };
      }
      return { ok: false, reason };
    },

    async remove(key, opts = {}) {
      const beatTime = Number.isInteger(opts?.beatTime) ? String(opts.beatTime) : "";
      const [res] = await redis([[
        "EVAL",
        REMOVE_SERVER_LUA,
        "3",
        entry(key),
        keysSet,
        ownerKey(key),
        key,
        ipPrefix,
        beatTime,
      ]]);
      if (Array.isArray(res) && Number(res[0]) === 1) return { ok: true };
      return { ok: false, reason: res?.[1] || "old" };
    },

    async all() {
      const [keys] = await redis([["SMEMBERS", keysSet]]);
      if (!keys || keys.length === 0) return [];
      const [values] = await redis([["MGET", ...keys.map(entry)]]);
      const gone = keys.filter((_, i) => !values[i]);
      if (gone.length) {
        await redis([["EVAL", PRUNE_KEYS_LUA, "1", keysSet, entryPrefix, ...gone]]);
      }
      return values.filter(Boolean).map((v) => JSON.parse(v));
    },

    async hasIcon(hash) {
      const [n] = await redis([["EXISTS", iconKey(hash)]]);
      return Number(n) === 1;
    },

    async putIcon(hash, png) {
      await redis([["SET", iconKey(hash), png.toString("base64"), "EX", String(ICON_KEEP_FOR)]]);
      return { ok: true };
    },

    async getIcon(hash, { stored = true } = {}) {
      // Nothing is kept in memory here: `stored: false` has nothing.
      if (!stored) return null;
      const [v] = await redis([["GET", iconKey(hash)]]);
      return v ? Buffer.from(v, "base64") : null;
    },

    async owners() {
      const [keys] = await redis([["SMEMBERS", keysSet]]);
      if (!keys || keys.length === 0) return new Map();
      const [ips] = await redis([["MGET", ...keys.map(ownerKey)]]);
      return new Map(keys.map((k, i) => [k, ips[i]]).filter(([, ip]) => ip));
    },

    async takeToken(bucket, ip, ratePerMin, burst) {
      if (!ip) return { ok: true };
      const nowMs = now();
      const cap = Math.max(1, Math.floor(burst)) * TOKEN_UNITS;
      const rate = refillUnitsPerMs(ratePerMin);
      const ttl = Math.max(60, Math.ceil(cap / rate / 1000) + 10);
      const [res] = await redis([[
        "EVAL",
        TOKEN_BUCKET_LUA,
        "1",
        rateKey(bucket, ip),
        String(nowMs),
        String(cap),
        String(rate),
        String(ttl),
        String(TOKEN_UNITS),
      ]]);
      if (Array.isArray(res) && Number(res[0]) === 1) return { ok: true };
      return { ok: false, retryAfter: Math.max(1, Number(res?.[1]) || 1) };
    },
  };
}

/** How often an instance copies its listings to the database and reads the others'. */
export const SYNC_EVERY_MS = 150_000;
/** After the database failed (its monthly allowance used up, say), how long it is left alone. */
export const SYNC_PAUSE_MS = 15 * 60_000;
/** The same for a database with no monthly allowance (MongoDB Atlas): copies agree within seconds. */
export const MONGO_SYNC_EVERY_MS = 10_000;
export const MONGO_SYNC_PAUSE_MS = 60_000;
/** A goodbye is copied at once, but not more often than this. */
export const GOODBYE_EVERY_MS = 60_000;
/** How long a goodbye is kept, so no stale copy of the listing outlives it. */
export const GOODBYE_KEEP_MS = 600_000;
/** Goodbyes kept for servers nobody here has seen: anybody can sign one. */
export const UNSEEN_GOODBYES = 200;
/** How long a request waits for the database at most. */
const SYNC_WAIT_MS = 2_000;

// EVAL compares, expires and admits against one snapshot. Keep raw JSON: a
// cjson round trip would turn the listing's empty player array into an object.
export const COPY = `
local now, cap, per, limit = tonumber(ARGV[1]), tonumber(ARGV[2]), tonumber(ARGV[3]), tonumber(ARGV[4])
local old, rows, owners, live, dead = {}, {}, {}, 0, 0
local budget = limit - cap
local function accept(k, raw)
  local ok, m = pcall(cjson.decode, raw)
  if not ok or type(m) ~= 'table' or type(m.value) ~= 'table' or m.value.key ~= k
    or type(m.value.time) ~= 'number' or type(m['until']) ~= 'number' or m['until'] <= now
    or type(m.owner) ~= 'string' then return end
  local prev = rows[k]
  if prev and prev.value.time >= m.value.time then return end
  -- Reserve every live slot. A departure replacing a live row always wins.
  if m.gone and not prev and dead >= budget then return end
  local active = prev and not prev.gone
  local owner = m.owner
  if not m.gone then
    if not active and live >= cap then return end
    if owner ~= '' and (not active or owner ~= prev.owner) and (owners[owner] or 0) >= per then return end
  end
  if active then
    live = live - 1
    owners[prev.owner] = owners[prev.owner] - 1
  end
  if not m.gone then
    live = live + 1
    owners[owner] = (owners[owner] or 0) + 1
  end
  if prev and prev.gone then dead = dead - 1 end
  if m.gone then dead = dead + 1 end
  m.raw = raw
  rows[k] = m
end
local flat = redis.call('HGETALL', KEYS[1])
for i = 1, #flat, 2 do
  old[flat[i]] = flat[i+1]
  accept(flat[i], flat[i+1])
end
for i = 5, #ARGV, 2 do accept(ARGV[i], ARGV[i+1]) end
-- Only replacements at capacity can overflow. Compare all versions before
-- retiring the earliest-expiring markers, so an old write cannot win this pass.
if dead > budget then
  local keys = {}
  for k, m in pairs(rows) do if m.gone then table.insert(keys, k) end end
  table.sort(keys, function(a, b)
    local x, y = rows[a]['until'], rows[b]['until']
    if x == y then return a < b end
    return x < y
  end)
  for i = 1, dead - budget do rows[keys[i]] = nil end
end
local set, del, result = {}, {}, {}
for k, m in pairs(rows) do
  table.insert(result, k)
  table.insert(result, m.raw)
  if m.raw ~= old[k] then
    table.insert(set, k)
    table.insert(set, m.raw)
  end
end
for k in pairs(old) do if not rows[k] then table.insert(del, k) end end
-- Chunk only oversized migrations/configurations beyond Lua's unpack stack.
for i = 1, #del, 4000 do redis.call('HDEL', KEYS[1], unpack(del, i, math.min(i+3999, #del))) end
for i = 1, #set, 4000 do redis.call('HSET', KEYS[1], unpack(set, i, math.min(i+3999, #set))) end
return result
`;

/**
 * COPY in JavaScript, for databases without Lua (MongoDB): the shared rows
 * `old` ([key, raw JSON] pairs) and this instance's `incoming` ones, compared,
 * expired and admitted against one snapshot exactly as COPY does. Returns the
 * rows to keep (a Map, key -> raw) and whether anything changed.
 */
export function copyRows(old, incoming, now, cap, per, limit) {
  const rows = new Map();
  const owners = new Map();
  let live = 0;
  let dead = 0;
  const budget = limit - cap;
  const isNum = (x) => typeof x === "number" && Number.isFinite(x);
  function accept(k, raw) {
    let m;
    try { m = JSON.parse(raw); } catch { return; }
    if (!m || typeof m !== "object" || Array.isArray(m) || !m.value || typeof m.value !== "object" ||
        m.value.key !== k || !isNum(m.value.time) || !isNum(m.until) || m.until <= now ||
        typeof m.owner !== "string") return;
    const prev = rows.get(k);
    if (prev && prev.value.time >= m.value.time) return;
    // Reserve every live slot. A departure replacing a live row always wins.
    if (m.gone && !prev && dead >= budget) return;
    const active = prev && !prev.gone;
    const owner = m.owner;
    if (!m.gone) {
      if (!active && live >= cap) return;
      if (owner !== "" && (!active || owner !== prev.owner) && (owners.get(owner) || 0) >= per) return;
    }
    if (active) {
      live--;
      owners.set(prev.owner, owners.get(prev.owner) - 1);
    }
    if (!m.gone) {
      live++;
      owners.set(owner, (owners.get(owner) || 0) + 1);
    }
    if (prev && prev.gone) dead--;
    if (m.gone) dead++;
    m.raw = raw;
    rows.set(k, m);
  }
  for (const [k, raw] of old) accept(k, raw);
  for (const [k, raw] of incoming) accept(k, raw);
  // Only replacements at capacity can overflow: retire the earliest-expiring markers.
  if (dead > budget) {
    const keys = [...rows].filter(([, m]) => m.gone).map(([k]) => k);
    keys.sort((a, b) => {
      const x = rows.get(a).until, y = rows.get(b).until;
      if (x === y) return a < b ? -1 : a > b ? 1 : 0;
      return x - y;
    });
    for (let i = 0; i < dead - budget; i++) rows.delete(keys[i]);
  }
  const kept = new Map([...rows].map(([k, m]) => [k, m.raw]));
  const was = new Map(old);
  const changed = kept.size !== was.size || [...kept].some(([k, raw]) => was.get(k) !== raw);
  return { rows: kept, changed };
}

/** Upstash Redis over its REST API: COPY as one EVAL, icons as plain keys. */
function upstashBackend({ url, token, fetchImpl, prefix }) {
  async function command(cmd) {
    const r = await fetchImpl(url.replace(/\/+$/, ""), {
      method: "POST",
      headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json" },
      body: JSON.stringify(cmd),
      signal: AbortSignal.timeout(SYNC_WAIT_MS),
    });
    if (!r.ok) throw new Error(`database: ${r.status}`);
    const { result, error } = await r.json();
    if (error) throw new Error(`database: ${error}`);
    return result;
  }
  return {
    async copy(ms, cap, per, limit, ops) {
      return command(["EVAL", COPY, "1", prefix + "synced", ...[ms, cap, per, limit].map(String), ...ops.flat()]);
    },
    setIcon: (hash, b64, seconds) => command(["SET", `${prefix}icon:${hash}`, b64, "EX", String(seconds)]),
    getIcon: (hash) => command(["GET", `${prefix}icon:${hash}`]),
  };
}

export function createSyncedStore({ url, token, fetchImpl = fetch, now = () => Date.now(),
  prefix = DEFAULT_PREFIX, limits = readLimits(), seed, waitMs, backend,
  syncEveryMs = SYNC_EVERY_MS, pauseMs = SYNC_PAUSE_MS }) {
  const db = backend || upstashBackend({ url, token, fetchImpl, prefix });
  const { maxServers, maxServersPerIp } = limits;
  // Reserve room for ten minutes of departures without charging them as live.
  const limit = maxServers + Math.max(maxServers, 2000);
  const memory = createMemoryStore({ now });
  const hints = publicHints({ now, maxServers, seed, waitMs });
  const changed = new Map();
  const gone = new Map();
  // A shared snapshot must not spend this instance's pending allowance.
  const unseen = new Set();
  let next = 0;
  let pause = 0;
  let nextGoodbye = 0;
  // Icons: hash -> { png, known (ms): until when the database surely has it }.
  // One command to give one, one to read one this instance hasn't; the
  // edge keeps what it served, so most reads never get here.
  const icons = iconCache();
  // Icons' own pause: set only by an icon command that failed. Icons also
  // wait out the listings' pause (the database is likely down), never the
  // other way round.
  let iconPause = 0;
  const iconsWait = () => Math.max(pause, iconPause);

  // Serialize operations on this instance, including snapshot installation.
  // A mutation arriving during a copy must not be erased by its reply.
  let tail = Promise.resolve();
  function queue(action) {
    const result = tail.then(async () => {
      const ms = now();
      for (const map of [gone, changed]) {
        for (const [k, m] of map) if (m.until <= ms) map.delete(k);
      }
      for (const k of unseen) if (!changed.has(k)) unseen.delete(k);
      return action();
    });
    tail = result.catch(() => {});
    return result;
  }

  async function sync(force = false) {
    const ms = now();
    if (ms < pause || (!force && ms < next)) return;
    try {
      const ops = [];
      // Apply departures first so replacements can use the freed slots.
      for (const removed of [true, false]) {
        for (const [k, m] of changed) if (!!m.gone === removed) ops.push([k, JSON.stringify(m)]);
      }
      const result = await db.copy(ms, maxServers, maxServersPerIp, limit, ops);
      if (!Array.isArray(result) || result.length % 2 || result.length > limit * 2) {
        throw new Error("database copy refused");
      }
      const rows = [];
      for (let i = 0; i < result.length; i += 2) rows.push([result[i], JSON.parse(result[i+1])]);
      // This snapshot includes our writes and excludes entries refused by caps.
      hints.reset();
      memory.clearRecords();
      gone.clear();
      changed.clear();
      unseen.clear();
      for (const [k, m] of rows) {
        if (m.gone) gone.set(k, m);
        else memory.merge(k, m);
      }
      for (const row of await memory.all()) {
        hints.remember(row);
      }
      next = now() + syncEveryMs;
    } catch (e) {
      pause = now() + pauseMs;
      console.error(`the list goes on from memory: ${e?.message || e}`);
    }
  }

  return {
    kind: db.kind || "synced",
    now,
    get: (key) => queue(async () => { await sync(); return memory.get(key); }),
    all: () => queue(async () => { await sync(); return memory.all(); }),
    owners: () => queue(() => memory.owners()),
    async display(probe) {
      await queue(() => sync());
      // Never hold the mutation queue across a peer request. A peer GET cannot
      // start another GET, even when the deployment routes us back to ourselves.
      if (!probe && now() < pause) await hints.refresh(gone);
      return queue(async () => {
        const servers = await memory.all();
        return now() < pause ? hints.show(servers) : { servers, cacheable: true };
      });
    },
    put: (key, value, seconds, opts = {}) => queue(async () => {
      if (gone.get(key)?.value.time >= value.time) return { ok: false, reason: "old" };
      const done = await memory.put(key, value, seconds, { maxServers, maxServersPerIp, ...opts, beatTime: value.time });
      if (done.ok) {
        hints.remember(value);
        gone.delete(key);
        unseen.delete(key);
        const m = memory.record(key);
        if (m) changed.set(key, m);
      }
      return done;
    }),
    remove: (key, opts = {}) => queue(async () => {
      const time = opts.beatTime;
      if (!Number.isInteger(time) || gone.get(key)?.value.time >= time) return { ok: false, reason: "old" };
      const seen = memory.record(key) !== null;
      // Only a live snapshot row or a locally accepted beat gets the fast path.
      // Bound local churn during outages separately from the shared markers.
      if (!gone.has(key) && ((!seen && unseen.size >= UNSEEN_GOODBYES) ||
          gone.size >= 2 * (limit - maxServers) + UNSEEN_GOODBYES)) {
        return { ok: false, reason: "global" };
      }
      const done = await memory.remove(key, opts);
      if (done.ok) {
        const m = { gone: true, value: { key, time }, owner: "", until: now() + GOODBYE_KEEP_MS };
        if (!seen && !gone.has(key)) unseen.add(key);
        hints.forget(key);
        gone.set(key, m);
        changed.set(key, m);
        const ms = now();
        const atOnce = seen && ms >= nextGoodbye;
        if (atOnce) nextGoodbye = ms + GOODBYE_EVERY_MS;
        await sync(atOnce);
        if (memory.record(key)?.value.time >= time || gone.get(key)?.value.time > time) return { ok: false, reason: "old" };
        if (!gone.has(key)) return { ok: false, reason: "global" };
      }
      return done;
    }),
    takeToken: (...args) => memory.takeToken(...args),
    async hasIcon(hash) {
      return (icons.get(hash)?.known ?? 0) > now();
    },
    async putIcon(hash, png) {
      let known = now() + ICON_KNOWN_MS;
      if (now() < iconsWait()) {
        // Shown from here meanwhile; asked for again once the database is back.
        known = iconsWait();
      } else {
        try {
          await db.setIcon(hash, png.toString("base64"), ICON_KEEP_FOR);
        } catch (e) {
          iconPause = now() + ICON_PAUSE_MS;
          known = iconPause;
          console.error(`icons go on from memory: ${e?.message || e}`);
        }
      }
      icons.set(hash, { png, known });
      return { ok: true };
    },
    async getIcon(hash, { stored = true } = {}) {
      const m = icons.get(hash);
      if (m) return m.png;
      if (!stored || now() < iconsWait()) return null;
      try {
        const v = await db.getIcon(hash);
        if (typeof v !== "string") return null;
        // Read, not given: the database's copy may be near its end, so the
        // server is still asked for it (known 0), which renews it.
        const png = Buffer.from(v, "base64");
        // A putIcon that finished while this read was under way knows more:
        // its `known` stays.
        if (!icons.get(hash)) icons.set(hash, { png, known: 0 });
        return png;
      } catch (e) {
        iconPause = now() + ICON_PAUSE_MS;
        console.error(`icons go on from memory: ${e?.message || e}`);
        return null;
      }
    },
  };
}

function makeDefault() {
  if (MONGODB_URI) {
    return createSyncedStore({
      backend: createMongoBackend({ uri: MONGODB_URI, prefix: DEFAULT_PREFIX, copyRows }),
      seed: deploymentSeed(), syncEveryMs: MONGO_SYNC_EVERY_MS, pauseMs: MONGO_SYNC_PAUSE_MS,
    });
  }
  if (URL_ && TOKEN) return createSyncedStore({ url: URL_, token: TOKEN, seed: deploymentSeed() });
  return createMemoryStore();
}
const defaultStore = makeDefault();
let active = defaultStore;

export let kind = active.kind;

/** Replace the active store (for tests). Pass null to restore the default store. */
export function setStore(custom) {
  active = custom || defaultStore;
  kind = active.kind;
}

export const now = () => active.now();
/** The stored entry for `key`, or null. */
export const get = (key) => active.get(key);
/** Keeps `value` for `key` for `seconds`, enforcing optional caps. */
export const put = (key, value, seconds, opts) => active.put(key, value, seconds, opts);
export const remove = (key, opts) => active.remove(key, opts);
/** Every live entry. */
export const all = () => active.all();
/** Consume one per-IP rate-limit token. */
export const takeToken = (bucket, ip, ratePerMin, burst) => active.takeToken(bucket, ip, ratePerMin, burst);
/** Whether the database surely has the icon `hash` (else the server is asked for it). */
export const hasIcon = (hash) => active.hasIcon(hash);
/** Keeps the icon `hash` (a checked PNG, as a Buffer). */
export const putIcon = (hash, png) => active.putIcon(hash, png);
/** The icon `hash` as a Buffer, or null. */
export const getIcon = (hash, opts) => active.getIcon(hash, opts);
/** Key -> the address its heartbeats come from, where the store knows it. Never part of a listing. */
export const owners = async () => (active.owners ? active.owners() : new Map());
export const display = async probe => active.display ? active.display(probe) : { servers: await active.all(), cacheable: true };
