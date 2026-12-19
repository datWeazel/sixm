// Portions ported from GotTwoApples (https://github.com/TideOPL/GotTwoApples), master/src, by TideOPL, GPL-3.0-or-later.
// Checking a heartbeat: the signature, the time, and what a listing may say.
// The format is larp-net's `list` module: { payload: "<json>", sig: "<hex>" },
// the payload signed (Ed25519) by the server's key, which it names.

import { createPublicKey, verify } from "node:crypto";
import { isIP } from "node:net";
import { clientAddress, readLimits } from "./limits.js";
import { HASH as ICON_HASH } from "./icons.js";

/** How often a game server beats (larp-net `list::HEARTBEAT_EVERY`, s). */
export const HEARTBEAT_EVERY = 90;
/** Room for a heartbeat arriving late: request time, retries, timer drift (s). */
export const LATE_BEAT = 60;
/**
 * How long a server stays listed after its last heartbeat (s), on every copy
 * of the site: each drops it by its own clock, so a dead server leaves the
 * whole list this long after its last beat.
 *
 * Long enough that one lost heartbeat never hides a live server. The beat
 * after a lost one comes 2 x HEARTBEAT_EVERY (+ LATE_BEAT) after the last.
 * It may land on a copy that has just copied to the database, so it reaches
 * the database up to SYNC_EVERY_MS (lib/store.js, 150 s) later, and another
 * copy may have read the database just before that, so it reads it up to
 * SYNC_EVERY_MS later again: 2 x 90 + 60 + 2 x 150 = 540. Keep it under a
 * goodbye's life (GOODBYE_KEEP_MS, 600 s), or a stale copy could bring back a
 * server that said goodbye. test/synced.test.js checks both.
 */
export const KEEP_FOR = 540;
/** Heartbeats closer together than this are refused (s). */
export const BEAT_AT_MOST_EVERY = 10;
/** How far a heartbeat's clock may be from ours (s). */
export const CLOCK_SLACK = 300;

const HEX = /^[0-9a-f]+$/;
// SPKI DER header for a raw Ed25519 public key.
const ED25519_SPKI = Buffer.from("302a300506032b6570032100", "hex");

export function signedBy(keyHex, payload, sigHex) {
  if (typeof keyHex !== "string" || keyHex.length !== 64 || !HEX.test(keyHex)) return false;
  if (typeof sigHex !== "string" || sigHex.length !== 128 || !HEX.test(sigHex)) return false;
  try {
    const key = createPublicKey({ key: Buffer.concat([ED25519_SPKI, Buffer.from(keyHex, "hex")]), format: "der", type: "spki" });
    return verify(null, Buffer.from(payload, "utf8"), key, Buffer.from(sigHex, "hex"));
  } catch {
    return false;
  }
}

// Lengths count UTF-16 units, so the cut can split an emoji. Half an emoji
// (a lone surrogate) is dropped: strict JSON readers like serde_json refuse
// it, and one bad listing would break the whole list for them.
const text = (v, most) =>
  typeof v === "string"
    ? v.replace(/[\u0000-\u001f\u007f]|\p{Cs}/gu, "").trim().slice(0, most).replace(/\p{Cs}$/u, "")
    : "";
const int = (v, lo, hi) => (Number.isInteger(v) && v >= lo && v <= hi ? v : null);
// A host name: labels of letters, digits and inner dashes, 63 at most each,
// joined by dots, with an optional dot at the end.
const LABEL = /^[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?$/;
// Only letters, digits, dots, dashes and colons.
const HOST = /^[A-Za-z0-9.\-:]{1,253}$/;
// A host name or an IP (v4 or v6). Anything else (a port on the end, a lone
// dash or dots) would be listed with a join no game can reach.
const isHost = (v) => HOST.test(v) && (isIP(v) !== 0 || v.replace(/\.$/, "").split(".").every((l) => LABEL.test(l)));

/**
 * The listing a payload describes, or an error string.
 * `from` is the address the heartbeat came from (for servers that give none).
 */
export function listingOf(p, from) {
  const name = text(p.name, 48);
  if (!name) return "no name";
  const port = int(p.port, 1, 65535);
  if (port === null) return "a port 1-65535";
  const max_players = int(p.max_players, 1, 1024);
  if (max_players === null) return "max_players 1-1024";
  const version = int(p.version, 1, 1_000_000);
  if (version === null) return "a protocol version";
  if (typeof p.fingerprint !== "string" || p.fingerprint.length !== 64 || !HEX.test(p.fingerprint.toLowerCase())) {
    return "a certificate fingerprint (64 hex digits)";
  }
  let address = null;
  if (p.address !== undefined && p.address !== null && p.address !== "") {
    if (typeof p.address !== "string" || !isHost(p.address)) return "an address that is a host name or an ip";
    address = p.address;
  }
  const host = address || from;
  if (!host) return "no address, and none seen";
  // An icon is optional, and older servers send none: a hash that isn't
  // one is dropped, never a reason to refuse the listing.
  const icon = typeof p.icon === "string" && ICON_HASH.test(p.icon) ? p.icon : undefined;
  const tags = Array.isArray(p.tags) ? p.tags.map((t) => text(t, 20).toLowerCase()).filter(Boolean).slice(0, 8) : [];
  // Older servers can send the whole roster. A newer one may send fewer
  // names and a total. In both cases keep at most 256 names.
  const players = [];
  let count = 0;
  if (Array.isArray(p.players)) {
    for (const raw of p.players) {
      const player = text(raw, 32);
      if (!player) continue;
      if (players.length < 256) players.push(player);
      if (++count === max_players) break;
    }
  }
  if (Number.isInteger(p.player_count)) {
    count = Math.max(count, Math.min(max_players, p.player_count));
  }
  return {
    name,
    description: text(p.description, 300),
    tags,
    address,
    port,
    players,
    ...(count > players.length ? { player_count: count } : {}),
    max_players,
    fingerprint: p.fingerprint.toLowerCase(),
    version,
    ...(icon ? { icon } : {}),
    join: host.includes(":") ? `[${host}]:${port}` : `${host}:${port}`,
  };
}

/** The address a request came from (Vercel's headers, or right-to-left XFF). */
export function fromAddress(request, trustedProxy) {
  return clientAddress(request, trustedProxy ?? readLimits().trustedProxy);
}
