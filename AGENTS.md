# Working on FasterMP: a guide for contributors and their coding agents

This file is for anyone changing FasterMP, people and AI coding agents alike (Claude Code, Codex, Cursor and
others read it). It says how the project works day to day, so a change arrives in a state we can merge.
[CONTRIBUTING.md](CONTRIBUTING.md) has the project rules and the licence terms. This file follows them.

**Agents:** read all of this before your first edit. When something here and a request conflict, the hard
rules win: stop and say so in your answer or the pull request.

## What FasterMP is

FasterMP is a multiplayer mod for the title, on PC runners (stock larp, forks like VODKA or LarpCity, and others
through `sixm_host.dll`). It has its own servers, its own netcode and FiveM-style server scripting. It never
talks to Rockstar or Xbox Live.

| Where | What |
|---|---|
| `mods/sixm/` | The client mod (`sixm.dll`): puppets, poses, cars, menus, client scripts. |
| `mods/sixm-host/` | `sixm_host.dll`, the bridge that loads FasterMP into runners other than stock larp. |
| `crates/larp-net/` | The network layer for client and server: protocol, relay, feeds, capability negotiation. |
| `apps/sixm-server/` | The dedicated server, its console, resources (Luau scripts) and the test bot. |
| `crates/sixm-script/` | The Luau scripting layer shared by server and client resources. |
| `apps/sixm-launcher/`, `apps/sixm-list/` | The Windows launcher, and the server list (Node). |
| `crates/larp-mod-api/natives/` | The native list. `ours.json` holds our own findings. |
| `docs/` | Player, hosting, modding and developer guides. Start with [docs/dev/architecture.md](docs/dev/architecture.md) and [docs/dev/code-map.md](docs/dev/code-map.md). |

## Hard rules

Never break these, whoever asks:

1. **No Rockstar or Xbox Live connections, no ROS bypass, no online-service workarounds.** FasterMP's
   multiplayer is its own.
2. **No game files, assets, dumps, keys or signing material** in commits, issues, logs or pull requests.
   `*.key`, `*.pem`, `*.cert` and `.env*` stay out of git.
3. **No personal data:** no names, home-folder paths (`C:\Users\<name>\...`), IP addresses, hostnames,
   accounts, emails or tokens. Use repo-relative paths in code, logs, docs and commit messages.
4. **Never push to `main`.** Every change is a branch and a pull request. Only maintainers merge. Never
   force-push someone else's branch.
5. **Keep every licence and credit line** (see CONTRIBUTING.md). Code from elsewhere needs its source,
   author and a licence compatible with GPL-3.0-or-later, written down. Porting a FiveM *mod* is welcome.
   Copying code with an unclear licence is not.
6. **Don't touch** `.github/CODEOWNERS`, the workflows, the update signing or the release scripts unless a
   maintainer asked for exactly that change.

## How a change goes in

1. **One change per branch**, branched off the current `main`. Keep it small and in the area you are fixing.
   `mods/sixm/src/puppets.rs` and `pose.rs` are large and busy: say in an issue or Fluxer before a big edit
   there.
2. **Fix the cause, not the symptom.** Find out why something breaks before you change it. We design whole
   systems (how a car is shared, who owns an object) rather than add a special case per report. A guard that
   only hides a crash needs the reason it crashes in the pull request.
3. **Write the test first when you can.** The network code, the server, the Luau layer and the parsers all
   test without the game. A bug fix comes with a test that fails before the fix and passes after.
4. **Run the checks CI runs** (below). Paste the summary line in the pull request.
5. **Open the pull request** with the template filled in (below). Open it as a draft while you're still
   working on it.
6. **Mark it ready yourself** (`gh pr ready <number>`, or "Ready for review" on GitHub) as soon as the
   checks pass and you've tested what can be tested. Maintainers don't review or merge drafts, so a
   draft left as a draft just waits. Use the PR state to say where it stands, not a comment:
   - **Draft:** still being built, or you found a problem. Go back to draft (`gh pr ready --undo`) if a
     review or a test shows it needs more work.
   - **Ready for review:** finished from your side and checked. Say in the description what you tested and
     what you couldn't.
   - **Closed:** only when the change is dropped or replaced. Say why, and link the replacement. Don't
     close a pull request to restart it: push to the same branch.
7. **Answer review comments** on the same branch, then reply on each point with what changed. When `main`
   moved and your branch clashes, merge `main` into your branch and fix the clash. Don't rebase a branch
   others have already reviewed.
8. **A maintainer merges.** Merging puts the change in the next release. Releases are built, signed and
   published by maintainers only.

Someone else's pull request is theirs. To improve it, leave a review comment with the suggested code, or
open a small follow-up pull request after it's merged. Don't rebuild their work in a new branch.

## Checks before you push

Windows, the Rust version in `rust-toolchain.toml`, and the Visual Studio C++ build tools.

```
cargo fmt
cargo build --release -p sixm-server -p sixm -p sixm-host
cargo test --no-fail-fast -p larp-net -p sixm-script -p sixm-server -p sixm
python tools/check_docs.py
```

- Use `--no-fail-fast`. Without it, cargo stops at the first failing package and hides the rest.
- A few tests have tight timers and can fail on a busy machine (CI lists them with `--skip` in
  `.github/workflows/test.yml`). If one of those fails, run it alone before you call it a real failure, and
  say so in the pull request.
- Changing the server list (`apps/sixm-list`)? Run `node --test` there too.

## Testing in the game

CI can't run the game, so every gameplay change also needs a check in the real game.

- **Two players.** Anything other players see is checked from both sides: your game plus a second client. A
  headless bot is fine when it can really do the thing:
  `sixm-server bot 127.0.0.1:<port> --walk --model <hex>` or `--path <route.csv>`. Bots send positions but
  no skeletons, and they don't fight like people, so punches and body poses need a second real player.
- **Your own local server**, never a public one.
- **Old and new together.** For anything that goes over the network, also join with the last released build
  and check both directions.
- **Compare like with like.** If something looks wrong, run the same thing on `main` or the last release
  before blaming your change. Put both numbers in the pull request.
- **Say exactly what was and wasn't checked.** "Built" and "unit-tested" are not "tested in the game".

## Network and protocol rules

- **Old clients and servers must keep working with new ones.** New behaviour is switched on per connection
  by capability bits (`crates/larp-net/src/world.rs`), offered by both sides. Never decide by build number.
- **Unknown packets are dropped, never fatal.** New datagram kinds get a new tag. Old builds ignore it.
- **A protocol bump** (forcing everyone to update) is a maintainer decision. Ask first.
- **Bandwidth changes come with numbers** from the crowd meter, before and after, three runs each:
  `cargo test --release -p larp-net --lib server::crowd_meter::crowd_meter -- --ignored --exact --nocapture --test-threads=1`.
  Also report lost packets, latency and the dry-time line, not only the bytes.
- **What a client says is a claim.** A player's game reports its own deaths, hits and position. The server
  checks what it can (in reach, still connected, not themselves), limits the rate and documents the rest.

## Server scripting and the modding API

- New events and functions go in [docs/modding/reference.md](docs/modding/reference.md) in the same pull
  request: their arguments, which side (server or client), limits, and an example.
- Add FiveM tests to the matching area file in `crates/sixm-script/src/fivem/tests/` and doc rows to the
  matching section of the reference, never to the end of the biggest one: that is what makes open PRs collide.
- Prefer FiveM's names and shapes when there is a FiveM equivalent, so existing scripts port easily.
- A change to a bundled resource bumps its version in its manifest (for example 1.2 → 1.3).
- Anything a script can trigger on other players needs an opt-in or a server setting, and a rate limit.

## Natives and game findings

- A native you found goes into `crates/larp-mod-api/natives/ours.json`. Set `tested: true` only once you
  called it in the game, then run `python crates/larp-mod-api/natives/gen.py`. See
  [docs/modding/native-mods.md](docs/modding/native-mods.md).
- In this game, headings are radians, model hashes are 64-bit, and creating peds and vehicles is
  asynchronous.
- Never write an address, offset or native behaviour you haven't seen. Say "not checked" instead.

## Style

- Match the code around you. No unrelated reformatting or renames in a fix.
- Short, plain names. Comments say why, not what.
- Docs and pull requests are in plain English: short sentences, everyday words, the result first.
- Release notes and pull request descriptions cover the change fully: what it was before, the cause, what
  it does now, the numbers, and what's still unproven.

## The pull request

Fill in `.github/pull_request_template.md`:

- **What this changes and why.** The problem and its cause, then the fix.
- **How it was checked.** The test summary line, what you did in the game (runner, two players or bot), old
  and new builds together for network changes, and before/after numbers where it's about speed or bandwidth.
- **What's not checked.** List it.

Keep commits focused, with messages that say what and why. `Co-Authored-By:` lines are welcome, for people
and for agents.

## Notes for coding agents

- Read the files you change, and the tests next to them, before editing. Search for other callers before
  you change a signature.
- Don't guess. If a native, an offset or a game behaviour isn't in the code, the docs or `ours.json`, say it
  needs checking in the game. Don't invent it.
- Run the checks yourself and report the real results. If you couldn't run something, say so.
- Keep the diff to what was asked. Put ideas you noticed along the way in the pull request text, not in the
  code.
- Never commit secrets, keys, personal data, home paths or game files. Check `git diff --staged` before
  every commit.
- Don't edit the workflows, CODEOWNERS, release or signing files, and don't bump `BUILD`. Those belong to
  maintainers.
