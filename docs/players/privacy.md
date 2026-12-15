# What SixM shares

**Before joining**, you can open the SixM console (normally F9), type
`reports off` and press Enter. Type `reports` to verify the setting.
Ordinary crash reporting starts **on**. Additional fatal metadata starts
**off**. A report can go to the **next server you join**, even if the
problem happened elsewhere. Turning reports off is not an offline mode.

## Playing on a server

- A network connection exposes your network address to its other end.
  The [client](../../crates/larp-net/src/client.rs) sends a character name,
  stable public identity key, signed proof, protocol, build and supported
  features. The private file `identity.key` stays local. Don't share it.
  Changing names doesn't change your key.
- Other players can receive your ID, name and public key in player
  information. A [server listing](../../apps/sixm-server/src/main.rs) can
  show your name publicly. A host can tie names and saved data to your
  key. For example, the stock [save script](../../apps/sixm-server/resources/save/server.luau)
  saves your position and character model in zone 0 after setup.
- The server receives your mode, scene changes and gameplay updates:
  position, movement, character and clothes, animations, combat, vehicle
  and seat state, shared objects and related events. It relays information
  to other players. Scripts can exchange additional events, including UI
  responses. Only join hosts you trust.
- Chat, including whispers, travels through the server. The supplied
  [chat script](../../apps/sixm-server/resources/chat/server.luau) prints
  public and nearby messages, not whisper text. That isn't a guarantee
  about other scripts or hosts. Don't send secrets.
- Voice defaults to enabled on voice servers. Holding your talk control
  sends audio through the server for nearby listeners. Muting a player
  changes what **you hear**. Use F9 `voice off` to stop voice, not just
  mute someone. `voice diag` sends diagnostic counts, not recorded audio.
- The client sends [statistics](../../mods/sixm/src/stats.rs) such as
  player IDs, movement smoothing and timing, event information, build and
  one word on whether its updater works (such as `ok`, `off` or `blocked`).
  Connection recovery can include seconds away. These are separate from
  crash reports; `reports off` does **not** stop all statistics.

Outside gameplay, browsing can query a list service and your local network.
Joining can use an introduction service. Update checks contact a release
service. `autojoin off` disables startup rejoining, not those services.
`disconnect` leaves and clears the last server, not all local history.
A `no-update.txt` marker in the [SixM data folder](troubleshooting.md#reporting)
disables the in-game updater, not the separate launcher.

## Ordinary reports

With reports enabled, these are separate paths, not one file upload:

- [Session ending](../../mods/sixm/src/ending.rs): a normal goodbye or
  a Windows exit code on a crash when possible. A later join can report
  closed, crashed, externally ended or lost connection, plus how many
  minutes ago the session began. A normal goodbye still works with
  reports off.
- [Crash receipt](../../mods/sixm/src/crash.rs): the newest eligible local
  `crash-*.txt` summary, at most three days old, supplies a numeric run
  date/time and terminal exception code or `unknown`. SixM records a
  matching acknowledgement. It doesn't send the raw run log as a receipt.
- [Crash location](../../mods/sixm/src/crash_place.rs): build, exception
  number, age, module labels and relative code locations, including up to
  16 calls. It can include access type, a small near-zero value or a
  marker for a larger one, and whether SixM was working. Recognised labels
  can reveal a driver, overlay, recorder or mod involved in the crash.
  Unrecognised modules don't send their filenames. Turning reports off
  clears the pending `crash-place.txt` record.
- [Game diagnostics](../../mods/sixm/src/titlecrash.rs): a title crash
  can supply a timestamp, runtime, frame, memory and population counts.
  During play, fault diagnostics can include a game function's name or
  hash, location and blocked flag, and movement and rendering checks.

## Optional fatal metadata

Only if you want this, connect to the intended server and use F9
`reports fatal on`. Ordinary reports must be on. For qualifying **future**
terminal errors, a later join with that configured address and fingerprint
(if used) can send a report ID, UTC time and its basis, exception code,
recognised module and relative offset if known, reporting build and an
unknown-origin field. The [fatal report](../../mods/sixm/src/fatal.rs)
doesn't include raw logs, memory or a register dump. The server knows
which connection submitted it, not necessarily where it happened.
The matching [crash resource](../../apps/sixm-server/resources/crash/server.luau)
is needed for acknowledgement.

Use `reports fatal off` to revoke this choice. `reports off` disables
both. `reports on` doesn't restore a revoked fatal opt-in. Check for
save errors. A setting change can't recall data already received.

## Bug reports and the flight recorder

The [flight recorder](../../mods/sixm/src/recorder.rs) keeps recent
gameplay locally (up to 90 seconds and 900 lines), including in-game
positions, vehicle and player IDs, network timing and events. An upload
can include the latest 450 scrubbed lines, a reason and a report ID.
The previous flight file isn't attached to a crash receipt.

- With ordinary reports on, certain replication problems can trigger
  automatic uploads. The server can also request a flight report.
  `reports off` stops both paths, not local recording.
- `/bug` sends your description even with reports off. The
  [bug script](../../apps/sixm-server/resources/bug/server.luau) stores
  it with server uptime, name, key prefix, zone, position and other
  players' IDs and distances when available. It requests the flight too.
- F9 `report` explicitly requests a manual upload even with reports off.
  [Uploads](../../mods/sixm/src/net.rs) share a 30-second limit; the
  console response isn't confirmation of receipt.

The [spawn logs](../../mods/sixm/src/spawn_trace.rs) are separate local
diagnostics. They record dispatch and return details, not proof that a
spawn completed. See [log locations and safe reporting](troubleshooting.md#reporting).

## Discord

If Discord's desktop app is open, your profile shows that you play SixM: “In the menus”, “Story mode” or
“Playing online”, and for how long. Never which server, who is there or any address.

It's on unless you turn it off: **Settings > General > Show SixM on Discord**, or `mod sixm discord off`.
Your profile clears right away and it stays off.
