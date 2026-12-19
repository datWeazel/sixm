#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Tests the PS5 bridge with no PS5: everything runs on this Linux machine and nothing leaves it.
#
#   apps/ps5-bridge/tests/no_ps5.sh [results folder]
#
# On the console the bridge is a PS5 payload. That build can't run on Linux (it makes raw FreeBSD system calls),
# so this builds the SAME bridge source for Linux and puts a fake PS5 (tests/fake_ps5.py, the game side of
# Leonida Duo M15b) where the game's relay would be. What runs:
#   - a private server on 127.0.0.1:30120, made fresh in the results folder;
#   - the bridge, joined as "PS5" (#1), with the scripts, the companion page on 127.0.0.1:30182 and a fake server list;
#   - "Chatter", a bot standing as a PC player (#2): says something every 7 s, hits the PS5 every 3 s;
#   - the fake PS5: walks, presses L1+Right (chat), hits Chatter, takes Chatter's damage, dies and respawns,
#     and answers the keyboard request with typed text.
#     The run uses --ps5-keyboard: the fake console answers as the PS5's keyboard does (TEXT). The bridge's own
#     keyboard (the default since M15b76) has its unit tests in src/osk.rs.
# Needs: Rust, python3, curl. From the community PS5 port (Leonida Duo + bridge, GPL-3.0-or-later).
set -u
HERE="$(cd "$(dirname "$0")/.." && pwd)"          # apps/ps5-bridge
ROOT="$(cd "$HERE/../.." && pwd)"                    # the repository
FAKE="$HERE/tests/fake_ps5.py"
for p in 30120 30180 30182 30199; do
  if ss -lun 2>/dev/null | grep -q ":$p\b" || ss -ltn 2>/dev/null | grep -q ":$p\b"; then echo "port $p is in use: stop what uses it first" >&2; exit 1; fi
done
T="${CARGO_TARGET_DIR:-$ROOT/target}/release"
echo "building the server and the bridge (Linux, no voice)..."
(cd "$ROOT" && cargo build --release -q -p sixm-server -p sixm-ps5-bridge) || exit 1

R="${1:-$(mktemp -d)}"; mkdir -p "$R/server"; echo "results: $R"
PIDS=(); cleanup() { for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null; done; wait 2>/dev/null; }; trap cleanup EXIT
(cd "$R/server" && "$T/sixm-server" init > ../server-init.log 2>&1)
(cd "$R/server" && exec "$T/sixm-server" --no-open-port --bind 127.0.0.1:30120 < <(tail -f /dev/null) > ../server.log 2>&1) & PIDS+=($!)
for i in $(seq 30); do grep -qE '[0-9a-f]{64}' "$R/server.log" 2>/dev/null && break; sleep 0.5; done
FP=$(grep -ohE '[0-9a-f]{64}' "$R/server.log" | head -1)
[ -n "$FP" ] || { echo "the server didn't start: $R/server.log" >&2; exit 1; }
# a fake public server list with one server (this one), so the browser has something to show
mkdir -p "$R/list/api"
printf '{"servers":[{"name":"Test server (fake list)","description":"no-PS5 test","tags":[],"port":30120,"players":["Chatter"],"max_players":32,"fingerprint":"%s","version":0,"key":"00","join":"127.0.0.1:30120","seen":0}]}' "$FP" > "$R/list/api/servers"
(cd "$R/list" && exec python3 -I -m http.server 30199 --bind 127.0.0.1) > "$R/list.log" 2>&1 & PIDS+=($!)
(cd "$R" && exec "$T/sixm-ps5-bridge" 127.0.0.1 --name PS5 --key ps5.key --listen 127.0.0.1:30180 --feed --ps5-keyboard \
    --companion 127.0.0.1:30182 --list http://127.0.0.1:30199 --cache "$R/cache") > "$R/bridge.log" 2>&1 & PIDS+=($!)
sleep 3
# the bridge joined first: it is #1, the bot #2
"$T/sixm-server" bot 127.0.0.1 --name Chatter --key "$R/bot.key" --stand --chat "hello from the PC" --chat-every 7 \
    --hit 1 --hit-every 3 --damage 40 --seconds 45 > "$R/bot.log" 2>&1 & PIDS+=($!)
python3 -I "$FAKE" 40 2 > "$R/fake_ps5.log" 2>&1 & FK=$!; PIDS+=($FK)
# the server browser, asked for once (on the PS5 this is the companion page's refresh button)
sleep 6; TOK=$(grep -oE '\?t=[0-9a-f]+' "$R/bridge.log" | head -1 | cut -c4-)
curl -s -X POST --data-binary '' "http://127.0.0.1:30182/browse?t=$TOK" > /dev/null
wait $FK; sleep 1
curl -s "http://127.0.0.1:30182/state?t=$TOK" > "$R/state_end.json"
cleanup; trap - EXIT

# ---- verdict ----
python3 -I - "$R" B <<'PY'
import ast, json, os, re, sys
R, ver = sys.argv[1], sys.argv[2]
rd = lambda f: open(os.path.join(R, f), errors="replace").read() if os.path.exists(os.path.join(R, f)) else ""
fake, bridge = rd("fake_ps5.log"), rd("bridge.log")
m = re.search(r"^counts: (\{.*\})$", fake, re.M)
c = ast.literal_eval(m.group(1)) if m else {}
try: st = json.loads(rd("state_end.json"))
except Exception: st = {}
checks = [
    ("bridge joined the server",                    "joined" in bridge.lower()),
    ("fake PS5 saw STATUS joined=1",                "STATUS joined=1" in fake),
    ("panels arrived (chat box drawn)",             c.get("panel", 0) > 0),
    ("feed messages arrived (NOTIFY)",              c.get("notify", 0) > 0),
    ("controller reached the scripts (PAD)",        c.get("pad_sent", 0) > 0),
    ("damage from the PC bot arrived (CMD damage)", c.get("damage", 0) > 0),
    ("hits sent to the PC bot (HIT)",               c.get("hits_sent", 0) > 0),
    ("server browser listed the test server",       any("fake list" in s.get("name", "") for s in st.get("servers", []))),
]
if ver == "B":
    checks.append(("PS5 keyboard text sent (TEXT)",       c.get("text_sent", 0) > 0))
    checks.append(("typed text reached the chat",          "hello from the fake PS5" in fake.split("TEXT sent", 1)[-1]))
bad = 0
for name, ok in checks:
    print(("PASS " if ok else "FAIL ") + name); bad += not ok
print(f"\n{len(checks) - bad}/{len(checks)} passed. Logs: {R}")
sys.exit(1 if bad else 0)
PY
