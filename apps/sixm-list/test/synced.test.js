// Memory first, the database as a rare copy: lib/store.js createSyncedStore.

import assert from "node:assert/strict";
import { test } from "node:test";

import { GOODBYE_EVERY_MS, GOODBYE_KEEP_MS, SYNC_EVERY_MS, SYNC_PAUSE_MS, UNSEEN_GOODBYES, createSyncedStore } from "../lib/store.js";

// Model the database contract; this exercises the client, not a Lua runtime.
function database() {
  const hash = new Map();
  const db = { hash, commands: 0, broken: false, calls: 0 };
  db.fetchImpl = async (_url, { body }) => {
    db.calls++;
    if (db.broken) return Response.json({ error: "quota" });
    const [name, script, keys, key, now, cap, per, limit, ...ops] = JSON.parse(body);
    assert.deepEqual([name, keys, key], ["EVAL", "1", "sixm:synced"]);
    assert.ok(script.includes("HGETALL"));
    db.commands += 2;
    const rows = new Map();
    function accept(k, raw) {
      let m;
      try { m = JSON.parse(raw); } catch { return; }
      if (m.value?.key !== k || m.until <= +now || rows.get(k)?.value.time >= m.value.time) return;
      if (m.gone && !rows.has(k) && [...rows.values()].filter(x => x.gone).length >= limit - cap) return;
      if (!m.gone) {
        const others = [...rows.values()].filter(x => x.value.key !== k && !x.gone);
        if (others.length >= +cap || (m.owner && others.filter(x => x.owner === m.owner).length >= +per)) return;
      }
      rows.set(k, m);
    }
    for (const [k, raw] of hash) accept(k, raw);
    for (let i = 0; i < ops.length; i += 2) accept(ops[i], ops[i+1]);
    const dead = [...rows.values()].filter(x => x.gone)
      .sort((a, b) => a.until - b.until || (a.value.key < b.value.key ? -1 : 1));
    for (let i = 0; i < dead.length - (limit - cap); i++) rows.delete(dead[i].value.key);
    if (ops.length) db.commands++;
    if ([...hash.keys()].some(k => !rows.has(k))) db.commands++;
    hash.clear();
    for (const [k, m] of rows) hash.set(k, JSON.stringify(m));
    return Response.json({ result: [...hash].flat() });
  };
  return db;
}

const at = { ms: 1_000_000 };
const make = (db, limits) => createSyncedStore({ limits, url: "https://db.test", token: "t", fetchImpl: db.fetchImpl, now: () => at.ms });
const beat = (store, key, opts = {}) => {
  const time = Math.floor(at.ms / 1000);
  return store.put(key, { key, time, seen: time, players: [] }, 180, { ownerIp: "192.0.2.1", beatTime: time, nowSec: time, ...opts });
};
const names = async (store) => (await store.all()).map((s) => s.key).sort();

test("a used-up database doesn't take the list down, and is left alone", async (t) => {
  const said = t.mock.method(console, "error", () => {});
  const db = database();
  db.broken = true;
  const store = make(db);
  assert.deepEqual(await names(store), []);
  assert.equal((await beat(store, "a")).ok, true);
  for (let i = 0; i < 50; i++) assert.deepEqual(await names(store), ["a"]);
  assert.equal(db.calls, 1);
  // It recovers by itself, with what was listed meanwhile.
  db.broken = false;
  at.ms += SYNC_PAUSE_MS + 1;
  await beat(store, "a");
  await names(store);
  assert.deepEqual([...db.hash.keys()], ["a"]);
  assert.equal(said.mock.callCount(), 1);
});

test("requests don't each cost a command", async () => {
  const db = database();
  const store = make(db);
  for (let i = 0; i < 20; i++) {
    await beat(store, `s${i}`);
    for (let k = 0; k < 20; k++) await store.all();
    await store.get(`s${i}`);
    await store.takeToken("list", "192.0.2.9", 60, 20);
  }
  assert.ok(db.commands <= 3, `${db.commands} commands`);
  at.ms += SYNC_EVERY_MS + 1;
  await store.all();
  assert.equal(db.hash.size, 20);
});

test("a new instance starts with the list, and two agree within a minute", async () => {
  const db = database();
  const one = make(db);
  await beat(one, "a");
  await one.all();
  const two = make(db);
  assert.deepEqual(await names(two), ["a"]);
  at.ms += 5_000;
  await beat(two, "b");
  at.ms += SYNC_EVERY_MS + 1;
  await two.all();
  assert.deepEqual(await names(one), ["a", "b"]);
});

test("a server that said goodbye isn't brought back by the copy", async () => {
  const db = database();
  const one = make(db);
  await beat(one, "a");
  await one.all();
  at.ms += 10_000;
  assert.equal((await one.remove("a", { beatTime: Math.floor(at.ms / 1000) })).ok, true);
  assert.deepEqual(await names(one), []);
  at.ms += SYNC_EVERY_MS + 1;
  assert.deepEqual(await names(one), []);
  assert.equal(JSON.parse(db.hash.get("a")).gone, true);
  // And it can come back.
  await beat(one, "a");
  assert.deepEqual(await names(one), ["a"]);
});

test("listings run out, also in the database", async () => {
  const db = database();
  const store = make(db);
  await beat(store, "a");
  await store.all();
  at.ms += 181_000;
  assert.deepEqual(await names(store), []);
  for (let i = 0; i < 5; i++) {
    at.ms += SYNC_EVERY_MS + 1;
    await store.all();
  }
  assert.equal(db.hash.size, 0);
});

test("an unreadable or foreign record is skipped", async () => {
  const db = database();
  db.hash.set("x", "{");
  db.hash.set("y", JSON.stringify({ value: { key: "z", time: 5 }, owner: "", until: at.ms + 60_000 }));
  assert.deepEqual(await names(make(db)), []);
});

test("legacy rows, equal versions and an old write arriving after a renewal", async () => {
  const db = database();
  const old = make(db);
  const fresh = make(db);
  const time = at.ms / 1000;
  db.hash.set("legacy", JSON.stringify({ owner: "", until: at.ms + 180000, value: { key: "legacy", time } }));
  await beat(old, "a");
  at.ms += 1000;
  await beat(fresh, "a");
  await fresh.all();
  assert.deepEqual(await names(old), ["a", "legacy"]);
  assert.equal((await old.get("a")).time, Math.floor(at.ms / 1000));
  await make(db).remove("a", { beatTime: Math.floor(at.ms / 1000) });
  assert.deepEqual(await names(make(db)), ["a", "legacy"]);
});

test("goodbye and renewal in either order; old copies learn of a goodbye", async () => {
  for (const removeFirst of [true, false]) {
    const db = database();
    const one = make(db), two = make(db);
    await beat(one, "a");
    await one.all();
    await two.all();
    const time = Math.floor(at.ms / 1000) + 1;
    if (removeFirst) await one.remove("a", { beatTime: time });
    at.ms += SYNC_EVERY_MS + 5000;
    await beat(two, "a");
    await two.all();
    if (!removeFirst) await one.remove("a", { beatTime: time });
    assert.deepEqual(await names(make(db)), ["a"]);
    at.ms += GOODBYE_EVERY_MS;
    await one.remove("a", { beatTime: Math.floor(at.ms / 1000) + 1 });
    at.ms += SYNC_EVERY_MS + 5000;
    assert.deepEqual(await names(two), []);
    at.ms += 600000;
    await two.all();
    assert.equal(db.hash.size, 0);
  }
});

test("a stale copy cannot restore a listing or clean up a newer version", async () => {
  const db = database();
  const one = make(db), two = make(db);
  await beat(one, "a");
  await two.remove("a", { beatTime: Math.floor(at.ms / 1000) + 1 });
  assert.deepEqual(await names(one), []);
  at.ms += 2000;
  await beat(one, "a");
  at.ms += SYNC_EVERY_MS + 5000;
  await one.all();
  at.ms += SYNC_EVERY_MS + 1000;
  await beat(two, "a");
  await two.all();
  assert.deepEqual(await names(one), ["a"]);
  assert.deepEqual(await names(make(db)), ["a"]);
});

test("shared total and owner caps discard locally admitted excess", async () => {
  const db = database();
  const limits = { maxServers: 2, maxServersPerIp: 1 };
  for (const [key, ownerIp] of [["a","first"], ["b","first"], ["c","second"], ["d","third"]]) {
    const instance = make(db, limits);
    assert.ok((await beat(instance, key, { ownerIp })).ok);
    assert.deepEqual(await names(instance), key < "c" ? ["a"] : ["a","c"]);
  }
});

test("an update arriving during a copy survives its reply", async () => {
  const db = database();
  const instance = make(db);
  await Promise.all([instance.all(), beat(instance, "a")]);
  assert.deepEqual(await names(instance), ["a"]);
  at.ms += SYNC_EVERY_MS + 1000;
  await instance.all();
  assert.deepEqual(await names(make(db)), ["a"]);
});

test("during a refusal departures stay local and stale writes expire", async t => {
  t.mock.method(console, "error", () => {});
  const db = database(), one = make(db);
  db.broken = true;
  await one.all();
  await beat(one, "a");
  await one.remove("a", { beatTime: Math.floor(at.ms / 1000) + 1 });
  await beat(one, "b");
  assert.equal(db.calls, 1);
  db.broken = false;
  at.ms += SYNC_PAUSE_MS + 1;
  assert.deepEqual(await names(one), []);
  assert.equal(db.hash.size, 0);
  assert.equal(db.commands, 2);
});

test("a cold goodbye copies once; an older goodbye loses to the shared one", async () => {
  const db = database();
  const beatTime = Math.floor(at.ms / 1000);
  assert.ok((await make(db).remove("a", { beatTime })).ok);
  assert.equal(db.calls, 1);
  assert.deepEqual(await make(db).remove("a", { beatTime: beatTime - 1 }), { ok: false, reason: "old" });
  assert.equal(JSON.parse(db.hash.get("a")).value.time, beatTime);
});

test("made-up goodbyes neither use up the database nor the room for servers", async () => {
  const db = database();
  const store = make(db);
  const time = Math.floor(at.ms / 1000);
  await store.all();
  for (let i = 0; i < 5_000; i++) {
    const result = await store.remove(`made-up${i}`, { beatTime: time });
    assert.deepEqual(result, i < UNSEEN_GOODBYES ? { ok: true } : { ok: false, reason: "global" });
  }
  assert.ok(db.calls <= 2, `${db.calls} calls`);
  assert.equal((await beat(store, "real")).ok, true);
  at.ms += SYNC_EVERY_MS + 1;
  await store.all();
  assert.ok(db.hash.size <= UNSEEN_GOODBYES + 1, `${db.hash.size} kept`);
  assert.deepEqual(await names(make(db)), ["real"]);
});

function markers(db, n) {
  for (let i = 0; i < n; i++) {
    const key = "gone" + i;
    db.hash.set(key, JSON.stringify({ gone: true, owner: "", until: at.ms + 300000,
      value: { key, time: Math.floor(at.ms / 1000) - 1 } }));
  }
}

test("shared markers do not crowd out a remote goodbye; the pending budget refuses excess", async () => {
  const db = database(), receiver = make(db), writer = make(db);
  markers(db, UNSEEN_GOODBYES);
  await receiver.all();
  for (const k of ["remote", "extra"]) await beat(writer, k);
  await writer.all();
  const beatTime = Math.floor(at.ms / 1000) + 1;
  assert.ok((await receiver.remove("remote", { beatTime })).ok);
  for (let i = 1; i < UNSEEN_GOODBYES; i++) {
    assert.ok((await receiver.remove("pending" + i, { beatTime })).ok);
  }
  assert.deepEqual(await receiver.remove("extra", { beatTime }), { ok: false, reason: "global" });
  assert.equal(db.calls, 2);
  at.ms += SYNC_EVERY_MS + 1;
  assert.deepEqual(await names(receiver), ["extra"]);
  assert.equal(db.calls, 3);
  assert.equal(JSON.parse(db.hash.get("remote")).gone, true);
});

test("full goodbye allowance leaves every live slot available across instances", async () => {
  const db = database(), limits = { maxServers: 2, maxServersPerIp: 2 };
  markers(db, 2000);
  const one = make(db, limits), two = make(db, limits);
  await one.all();
  await two.all();
  const beatTime = Math.floor(at.ms / 1000) + 1;
  await one.remove("unknown", { beatTime });
  await beat(one, "a");
  await beat(two, "b");
  at.ms += SYNC_EVERY_MS + 1;
  await one.all();
  assert.deepEqual(await names(two), ["a", "b"]);
  assert.equal(db.hash.size, 2002);
  assert.equal(db.hash.has("unknown"), false);
  assert.ok((await two.remove("a", { beatTime })).ok);
  assert.equal(JSON.parse(db.hash.get("a")).gone, true);
  assert.equal(db.hash.size, 2001);
  assert.deepEqual(await names(two), ["b"]);
});

test("a server beating every 90 s to changing copies never drops off another copy", async () => {
  const { KEEP_FOR } = await import("../lib/listing.js");
  const db = database();
  const copies = [make(db), make(db), make(db)];
  const reader = make(db);
  const keep = (store, key) => {
    const time = Math.floor(at.ms / 1000);
    return store.put(key, { key, time, seen: time, players: [] }, KEEP_FOR, { ownerIp: "192.0.2.9", beatTime: time, nowSec: time });
  };
  await keep(copies[0], "steady");
  await copies[0].all();
  let seenOnce = false;
  for (let s = 0; s < 1800; s += 10) {
    at.ms += 10_000;
    if (s % 90 === 0) await keep(copies[(s / 90) % 3], "steady");
    for (const c of copies) await c.all();
    const shown = (await names(reader)).includes("steady");
    if (shown) seenOnce = true;
    if (seenOnce) assert.ok(shown, `dropped at ${s} s`);
  }
  assert.ok(seenOnce);
});

// One run of the list: two copies take a server's heartbeats in turn, a third
// only reads, and every copy has requests all the time, so each copies to and
// from the database at its own phase (`writerPhase`, `readerPhase`; the first
// writer at 0). The server beats every 90 s from `start`; beat `missed` never
// arrives and the next comes `late` seconds late; it beats four more times and stops.
// Returns where a copy that had shown the server lost it while it was still
// beating, and the last time any copy showed it after the last beat.
async function heartbeatsAcrossCopies({ writerPhase, readerPhase, start, missed, late, keep }) {
  const TICK = 15;
  const db = database();
  const copies = [make(db), make(db), make(db)];
  const phases = [0, writerPhase, readerPhase];
  const zero = at.ms;
  const due = [];
  for (let k = 0; k <= missed + 5; k++) {
    if (k !== missed) due.push({ at: start + 90 * k + (k === missed + 1 ? late : 0), copy: copies[k % 2] });
  }
  const last = due[due.length - 1].at;
  const shown = [false, false, false];
  let dropped = null, lastShown = null;
  for (let t = 0; t <= last + keep + 2 * TICK; t += TICK) {
    at.ms = zero + t * 1000;
    const beat = due.find((b) => b.at === t);
    if (beat) {
      // As the heartbeat route does: read the listing (which copies when due), then keep it.
      await beat.copy.get("steady");
      const time = Math.floor(at.ms / 1000);
      const put = await beat.copy.put("steady", { key: "steady", time, seen: time, players: [] }, keep,
        { ownerIp: "192.0.2.9", beatTime: time, nowSec: time });
      assert.ok(put.ok);
    }
    for (let i = 0; i < copies.length; i++) {
      if (t < phases[i]) continue;
      const on = (await names(copies[i])).includes("steady");
      if (on) shown[i] = true;
      if (t <= last && shown[i] && !on && !dropped) dropped = { copy: i, at: t };
      if (t > last && on) lastShown = t;
    }
  }
  return { dropped, lastShown, last };
}

test("one missed heartbeat never hides a server, whatever the copies' phases; a dead one leaves within KEEP_FOR", async () => {
  const { KEEP_FOR, HEARTBEAT_EVERY, LATE_BEAT } = await import("../lib/listing.js");
  const S = SYNC_EVERY_MS / 1000;
  // The worst case KEEP_FOR is made for: a beat is missed, the next comes up
  // to LATE_BEAT late and lands on a copy that has just copied (so it reaches
  // the database a whole SYNC_EVERY_MS later), and the reader copied just
  // before that (so it reads it a whole SYNC_EVERY_MS after that).
  assert.ok(KEEP_FOR >= 2 * HEARTBEAT_EVERY + LATE_BEAT + 2 * S, `KEEP_FOR ${KEEP_FOR} s`);
  assert.ok(KEEP_FOR * 1000 < GOODBYE_KEEP_MS, "a goodbye must outlive any copy of the listing");
  const hid = [];
  for (const late of [0, LATE_BEAT]) {
    for (const missed of [1, 2]) {
      for (let writerPhase = 0; writerPhase < S; writerPhase += 30) {
        for (let readerPhase = 0; readerPhase < S; readerPhase += 15) {
          const r = await heartbeatsAcrossCopies({ writerPhase, readerPhase, start: S, missed, late, keep: KEEP_FOR });
          if (r.dropped) hid.push({ late, missed, writerPhase, readerPhase, ...r.dropped });
          // Every copy drops it by its own clock, at the last beat + KEEP_FOR.
          assert.ok(r.lastShown === null || r.lastShown < r.last + KEEP_FOR, `shown at ${r.lastShown} s, last beat ${r.last} s`);
        }
      }
    }
  }
  assert.equal(hid.length, 0, `${hid.length} runs hid a beating server, first ${JSON.stringify(hid[0])}`);
});
