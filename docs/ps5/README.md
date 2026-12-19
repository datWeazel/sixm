# FasterMP on a PS5

*English | [Español](README.es.md) | [Português (Brasil)](README.pt.md)*

A jailbroken PS5 can join the same FasterMP servers as PC players. You send **one file**, `sixm-bridge-ps5.elf`. It carries the in-game part (Leonida Duo) and puts it into the game itself. **You don't need to find or send a separate Leonida Duo payload.**

## What you need

- A jailbroken PS5 with an ELF loader listening on port 9021, and ps5debug-NG loaded. Which firmware works depends on your jailbreak; the repository doesn't list firmware versions, so ask in the PS5 help channel on [Fluxer](https://fluxer.gg/5G405E0X).
- Your own copy of the game, version PPSA38500 01.002.001 exactly.
- A payload sender (any tool that sends a file to port 9021).
- No other GTA mod menu loaded. The in-game part refuses to go in after one.
- A way to put a text file on the console's `/data` folder (FTP, for example).

## Get the file

1. Open the [latest release](https://github.com/traidy2222/FasterMP/releases/latest).
2. Download `sixm-bridge-ps5.elf` and `sixm-bridge-ps5.elf.sha256`.
3. Check the file against the `.sha256` file.

Test builds from a pull request come from CI instead: the `ps5` workflow's artifact `sixm-bridge-ps5`, kept for 7 days. Use the release unless someone asks you to test a build.

## Send it

1. Make `/data/sixm-bridge/args.txt` on the console, one setting per line (`#` starts a comment):
   ```
   # the server: address[:port]
   203.0.113.5:30120
   # the server's certificate fingerprint (shown in the server list)
   --fp
   0123abcd...64 hex characters...
   --name
   PS5 Player
   --key
   ps5.key
   ```
2. Start the game and load into the world.
3. Send `sixm-bridge-ps5.elf` to port 9021 with your payload sender.
4. Wait a few seconds. The bridge puts the in-game part in and joins the server. If you sent it before the game was up, it tries again every 30 seconds.

You send it once. When a server moves to a newer build, the bridge updates itself.

## Pick and join a server

The server and your name come from `args.txt`. The server browser is a web page: on a phone on the same network open `http://<PS5-IP>:30182/?t=<token>`. The token is in `/data/sixm-bridge/bridge.log`. Your name always ends in ` [PS5]`.

Test on your own server first. Don't run two bridges with the same key: they kick each other off.

## What works, what doesn't yet

- Works: walking, driving, other players and their outfits, chat with the PS5 keyboard (L1 + Right; Circle closes it), server scripts' panels and notices, web-page menus shown as controller lists.
- Voice: only if `--ps5-voice` is in `args.txt`. Hold the touchpad to talk.
- Not yet: hitting PC players, crouch, and the server browser on the TV (use the phone page).
- Not yet tried on a console: web-page menus.

## Common errors

Read `/data/sixm-bridge/bridge.log` (over FTP). Also `/data/leonida_loader.log`.

| You see | What it means |
|---|---|
| `unknown option ... one item per line` | An option and its value share a line in `args.txt`. Put each on its own line, as above. |
| `game side: installed` | It worked. |
| `game side: GTA isn't running yet; sending it again in 30 s` | Load into the world. It tries again by itself. |
| `game side: no answer ... is ps5debug-NG loaded?` | Load ps5debug-NG, then send the file again. |
| `game side: the ELF loader ... didn't take it` | The loader on port 9021 isn't taking the file. Check it, or send the file by hand. |
| `watchdog: main loop stuck` | The bridge stops going round. After 60 seconds it exits by itself. The repository has no fix for it: send `bridge.log` to the PS5 help channel. |

## Report a bug

1. Say what you did, what you expected and what happened. Add your game version and which payload sender you use.
2. Attach `bridge.log` (and `/data/leonida_loader.log` if the game side failed).
3. Remove your IP address, names and keys from the text first.
4. Post it in the Fluxer bug-reports channel, or open an [issue on GitHub](https://github.com/traidy2222/FasterMP/issues).

More detail: [bridge README](../../apps/ps5-bridge/README.md).
