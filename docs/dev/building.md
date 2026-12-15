# Build and test

Use a Windows x64 MSVC developer shell (Visual Studio C++ build tools) with Rust installed through rustup. Start at the repository root. [rust-toolchain.toml](../../rust-toolchain.toml) selects Rust 1.98.1, the Windows x64 MSVC target, rustfmt and Clippy. The [workspace](../../Cargo.toml) declares edition 2024 and a 1.89 minimum; use the pinned toolchain for parity.

```powershell
rustup show
cargo build --release -p sixm-server -p sixm -p sixm-host
cargo test --no-fail-fast -p larp-net -p sixm-script -p sixm-server -p sixm
```

With Cargo's default output directory, look for `target/release/sixm-server.exe`, `target/release/sixm.dll` and `target/release/sixm_host.dll`. To play with your own build, copy **both** DLLs into the runner's mods folder, as in [Getting started](../players/getting-started.md): `sixm_host.dll` is what loads SixM in runners without Larp's mod API. This does not build the launcher. For the optional launcher see [build_launcher.ps1](../../tools/build_launcher.ps1), the [package README](../../apps/sixm-launcher/README.txt) and [release checks](releasing.md).

**For a build to play with, use `tools/build_nui.ps1` instead:**

```powershell
powershell -ExecutionPolicy Bypass -File tools\build_nui.ps1
cargo build --release --locked -p sixm-host
```

It puts the page helper and the free roam mod into `sixm.dll`, as releases have them. The plain `cargo build` above leaves both out: it's enough for the tests, but pages can't open, so F3 shows its simple text menu instead of the usual one.

## What GitHub checks

The commands above run the four packages without the CI timing exclusions. Both workflows run for pull requests and pushes to main.

- [test.yml](../../.github/workflows/test.yml) builds those three release packages on Windows. Its main test command skips `shared_drive_on_a_bad_link`, `memory_is_limited` and two long-line cases. Each long-line case must pass within three tries. The separate `net_sim` and script memory step is informational. On Ubuntu, the workflow runs `cargo test -p larp-net --lib -- keyfile identity tls`.
- [list.yml](../../.github/workflows/list.yml) uses Node 22 on Ubuntu. In `apps/sixm-list`, run `node --test` for the in-memory pass. CI also provides Redis 7 behind an HTTP adapter. When the Upstash test file exists, its dedicated pass requires zero skips. A local in-memory pass alone does not cover that backend.

## A test session without a game

Use a new empty working directory, not a live server folder. These PowerShell commands assume the default Cargo output path. Keep the generated files private. Run the first block from the repository root:

```powershell
$server = (Resolve-Path .\target\release\sixm-server.exe).Path
$session = New-Item -ItemType Directory -Path (Join-Path $env:TEMP ([guid]::NewGuid().ToString()))
Set-Location $session.FullName
& $server init
& $server --who home --no-open-port --bind localhost:30120
```

Check the selected UDP port in the output. The server may choose another if busy. For each test player, open a separate PowerShell at the repository root. Use the actual port and a different label for each bot. The following keeps each bot's identity in a fresh directory:

```powershell
$server = (Resolve-Path .\target\release\sixm-server.exe).Path
$botDir = New-Item -ItemType Directory -Path (Join-Path $env:TEMP ([guid]::NewGuid().ToString()))
Set-Location $botDir.FullName
$port = Read-Host 'Server UDP port'
$label = Read-Host 'Distinct test label'
& $server bot "localhost:$port" --name $label --walk --ping 2
```

Type `players` in the server console. Expect distinct entries and check the bot output for peer pings. Reusing an identity tests reconnection instead. Replace `--walk` with `--stand` for a stationary sender or `--path <csv>` for repeated recorded movement. See [the bot options](../../apps/sixm-server/src/main.rs) for path fields. Stop the bots, then the test server, with Ctrl+C. Bots exercise [network state](network.md), not game rendering.
