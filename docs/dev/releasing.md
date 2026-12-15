# Public release checks

This is a review checklist for the artifacts the repository defines. The [build workflows](building.md) do not publish releases; only the release button below does, for maintainers.

## The release button

Maintainers release from GitHub: **Actions → release → Run workflow** on `main`. The [workflow](../../.github/workflows/release.yml) builds the menus, free roam, the mod, the server and the launcher from `main`, signs the update, packs the ZIPs, checks everything ([release_ci.py](../../tools/release_ci.py)) and publishes the next `p<protocol>.<n>` release. The release announcement on Fluxer follows on its own.

Before pressing it:

1. Every change since the last release was tried in the game, and `main`'s `test` check is green.
2. `BUILD` in [update.rs](../../mods/sixm/src/update.rs) is raised by one, in a pull request. Tick **Only the server changed** instead when nothing but the server changed.
3. [.github/release-notes.md](../../.github/release-notes.md) holds the new notes, in a pull request: a sentence or two, then one `## Heading` per topic with bullets that start with a bold sentence (each heading becomes a card on Fluxer). Thank contributors in a `## 💜 Thank you` section. Anything below `<!-- github only -->` stays off Fluxer.

Tick **Dry run** to build, sign and check without publishing: the files go to the run's artifacts for three days.

The signing key exists only as the `SIXM_RELEASE_KEY` secret of the `release` environment. That environment gives it to runs from `main` only and asks a maintainer to approve each run. The workflow refuses a secret whose public half isn't the key the mod trusts, so it can never sign with a new key by mistake.

The button reuses the pinned `sixm_host.dll` ([host.sha256](../../apps/sixm-launcher/host.sha256), [host-source.json](../../apps/sixm-launcher/host-source.json)). When the host's own source changed since the release that shipped it, the run stops: that release is made by hand, with a new host and a new pin.

## Keep the version numbers distinct

- Compare `BUILD` in [the client updater](../../mods/sixm/src/update.rs) and [larp-net](../../crates/larp-net/src/lib.rs). [net.rs](../../mods/sixm/src/net.rs) has a `server_and_mod_ship_the_same_build` test. The number in an update manifest must exceed the installed build to trigger an upgrade.
- Check [protocol compatibility](network.md) independently. A new release number need not mean a new wire format. Neither the Cargo package version nor the ZIP filename is an updater build number.
- The [release profile](../../Cargo.toml) strips symbols and disables debug information. Remap build paths and check final artifacts for local paths before distribution.

## Verify the package you intend to ship

**Launcher.** [build_launcher.ps1](../../tools/build_launcher.ps1) uses a supplied `-HostDll` or the cached/downloaded host, checks it against [host.sha256](../../apps/sixm-launcher/host.sha256), then builds `sixm-launcher` with a locked release build. It invokes Python to scrub diagnostic paths and runs `--verify-host-package` on the result. `-Offline` requires a supplied or cached pinned host and locally available dependencies. A locally rebuilt DLL is not interchangeable just because its name matches.

[Launcher packaging](../../apps/sixm-launcher/package.ps1) verifies the embedded host again before making `dist/SixM-Windows-Launcher.zip` with the executable, two batch files and README. It refuses to overwrite an existing archive.

**Mod ZIP.** [package_mod.ps1](../../tools/package_mod.ps1) takes `-ClientDll` and `-HostDll`. It verifies the host hash but checks only the client's leading MZ bytes. Review the actual client build separately. The script refuses to overwrite `dist/sixm-mod-p11.zip`. Check the archive for `sixm.dll`, `sixm_host.dll`, `README.txt`, `LICENSE.txt`, `RNNOISE-LICENSE.txt` and `host-source.json`.

**Client self-update.** The [signing example](../../crates/larp-net/examples/sign-update.rs) produces `update.json` with `build` and the SHA-256 of the final `sixm.dll`, plus `update.sig` over those exact JSON bytes. Changing the DLL or reformatting the JSON invalidates the pair. The signing example can create a new identity if missing; that does not establish trust with existing clients. Never include private signing material in a package.

**Server self-update.** A server's console `restart` takes the server program named for its system from the latest release: `sixm-server.exe`, `sixm-server-linux-x86_64`, `sixm-server-linux-aarch64` ([restart.rs](../../apps/sixm-server/src/restart.rs)). It needs `update.json` signed and of a higher build. It then checks the program's SHA-256 against the manifest's `"servers": {"<file name>": "<sha256>"}`. A release without that map, or without the program in it, has no server update (`SHA256SUMS.txt` is not signed, so it is not used). Pass the server programs to the signing example after the out folder to add them to the map: older games ignore the field. Build Linux programs for glibc 2.36 or older (Debian bookworm, the Docker image's base), or the image's entrypoint won't pick them.

**Bundled resources.** A newer server updates the default resources it ships, replacing only versions some build shipped ([bundled.rs](../../apps/sixm-server/src/bundled.rs)). Folders written after this feature carry their own record; for older ones it uses [shipped-resources.txt](../../apps/sixm-server/shipped-resources.txt). Run `python tools/shipped_resources.py` after changing a bundled resource: the server's tests fail while the list lacks a bundled file's current version.

Review the three update assets together. The [update reader](../../crates/larp-net/src/update.rs) checks the signature, requires a newer build and verifies the DLL digest. It bounds text reads at 4 KiB and DLL reads at 64 MiB. The ZIP is not the self-update payload.
The release must serve `sixm.dll` with byte ranges (GitHub does): a download that was cut off asks for the rest only.
A game keeps a finished download in its data folder and checks signature and digest again before each use. When a
release is withdrawn (an older one is the latest again), a game drops the copy it already fetched at its next start,
if it can reach the release then. For the standalone server, use the [hosting guide](../../apps/sixm-server/HOSTING.md).
