# SixM browser UI (NUI)

Windows SixM clients built with the NUI helper can display transparent HTML, CSS
and JavaScript pages above the LARP game window, without changing the LARP binary.
The isolated helper uses the Microsoft Edge WebView2 Runtime. If it isn't
available, the game can keep running without browser panels; use F9 `nui status`
to check the last error. The existing native menus and regular scripts don't
require WebView2.

## Add a page to a resource

```toml
client_scripts = ["client.luau"]
ui_page = "ui/index.html"
files = ["ui/index.html", "ui/main.css", "ui/main.js"]
```

List the entry and every asset explicitly. Build npm frontends into static
assets first. Client bundle files are capped at 6 MiB. Bundles larger than the
768 KiB inline allowance use their own stream. Binary assets cost extra in
transport; see the [transport limits](crates/larp-net/src/proto.rs).
Bundle dependencies locally; remote pages and CDN dependencies aren't supported.
No additional HTTP listener or network port is needed.

In `client.luau`:

```lua
RegisterNUICallback("save", function(data, cb)
    if type(data) ~= "table" or type(data.name) ~= "string" then
        cb({ ok = false, error = "Expected a name" })
        return
    end
    cb({ ok = true })
    SetNuiFocus(false, false)
end)

register_command("myui", function()
    SetNuiFocusKeepInput(false)
    SetNuiFocus(true, true)
    SendNUIMessage({ action = "open" })
end)
```

In the browser:

```js
window.addEventListener('message', ({ data }) => {
  if (data?.action === 'open') openPanel();
});

const response = await fetch('/save', {
  method: 'POST',
  headers: { 'Content-Type': 'application/json' },
  body: JSON.stringify({ name: 'sample' }),
});
const result = await response.json();
```

Treat callback data as untrusted input. Reply once with `cb(...)`; a browser
callback isn't authority to change a server state. Validate on the server too.

`SetNuiFocus(keyboard, cursor)` gives an interactive page the active focus.
Call `SetNuiFocus(false, false)` to release it. A page can still render a HUD
without requesting focus; use a transparent page background and hide your modal
in response to a close message. `SetNuiFocusKeepInput(true)` disables SixM's
explicit game-input block. It doesn't duplicate ordinary Windows keyboard input
from the browser into the game. An F9 console or native SixM menu takes priority
whenever it is open. F9 `nui release` clears resource focus. If the browser has the keyboard,
use Ctrl+Shift+F8 to give it back. Stopping the
resource or disconnecting removes the pane.

### One shared view, pages loaded on use

Every resource page is an iframe in one transparent browser view over the
game, each from an origin of its own (`https://sixmnui.r<pid>-<n>.localhost`),
so a page can't read or script another page or the view around it. There is
no fixed page limit (a safety bound of 64 pages loaded at once makes the least
recently used idle page unload first). Pages keep the FiveM interface: the
`message` event with `.data`, `fetch('https://<resource>/<route>')` or
`fetch('/route')`, and `GetParentResourceName()`.

A page is loaded when it is first used: `SendNUIMessage`, `SetNuiFocus(true,
…)`, `SetNuiVisible(true)` or `SetNuiRect(…)`. Messages sent before it has
loaded wait and arrive in order after the page's `load` event. `IsNuiReady()`
is true for a page that can take messages: loaded, or not loaded yet but ready
to be (it loads on use). It is false while a page loads, for a while after a
page failed, and before the browser has started.

A loaded page is unloaded again after 60 s left alone (no message, no focus,
not shown or placed) unless it is persistent. Change the time with
`nui-idle-seconds.txt` in the mod's data folder (`0` never unloads). A page is
persistent when:

- its resource calls `SetNuiPersistent(true)` (this also loads it now;
  `SetNuiPersistent(false)` lets it unload again), or the page has
  `<meta name="sixm-nui-persistent" content="true">`, which also loads it
  when the resource starts; or
- it is used as an overlay: given a message, shown or placed while it doesn't
  have focus, and without taking or losing focus within 3 s of that (a HUD, a
  phone told the player's data while closed). Messages that open or close a
  menu around `SetNuiFocus` don't count.

A page that was unloaded loads fresh: whatever it only had in memory is gone.
SixM tells the resource: the Luau event `nui_ready` fires when its page has
loaded, with `true` when an earlier copy was unloaded, and `nui_unloaded`
fires when it is unloaded, so a resource can send its state again:

```lua
on("nui_ready", function(reloaded)
    if reloaded then SendNUIMessage({ action = "setup", config = config }) end
end)
```

(With the FiveM layer, `AddEventHandler("nui_ready", ...)` does the same.)

`IsNuiReady()` is false while the page loads again, so a resource that waits
for it to turn true (and then sends what the page needs) keeps working as is.

The focused page takes the mouse and keyboard; every other page lets the mouse
through. If a page's renderer fails, the page is
unloaded, gives up input focus, and loads again when next used (after a short
wait; after five failures in a row it stays off until its resource restarts).
F8 `nui status` lists the pages registered, loaded and kept loaded.

### Showing, placing and keeping a page

Every page covers the whole game window by default, drawn above the pages
before it. Three functions change that for the calling resource's page; each
returns `true` when it was applied:

- `SetNuiVisible(visible)` hides the page (`false`) without unloading it, or
  shows it again (`true`, which also loads it). A hidden page still gets its
  messages; it isn't drawn and takes no input.
- `SetNuiRect(left, top, width, height, pinned)` puts the page in part of the
  window, in fractions of the window from 0 to 1 (`SetNuiRect(0.75, 0, 0.25,
  0.4)` is the top right corner; other numbers are refused). The rect is the page's viewport. With
  `pinned` true the page draws above every page that isn't pinned, even the
  focused one, but it still takes no input unless it has the focus.
  `SetNuiRect()` without numbers makes the page full-window again.
- `SetNuiPersistent(keep)` keeps the page loaded (`true`, which also loads it
  now) or lets it unload again when idle (`false`); see above.

```lua
-- A small HUD in the bottom left corner, always above menus.
SetNuiRect(0.01, 0.75, 0.2, 0.2, true)
SetNuiPersistent(true)
SendNUIMessage({ action = "hud", health = 100 })
```

`no-nui-stage.txt` in the mod's data folder gives each resource page a browser
view of its own again, as in earlier builds (at most 24 at once). The F8
console and the server browser always keep their own views.

## Try the demo

On a separate test server, copy `examples/nui_demo` into its resources folder.
Refresh and start `nui_demo` in the server console if needed. Join with a
NUI-enabled SixM client in windowed/borderless mode. Run `/nuidemo` in chat
(or F9 `execute nuidemo` then close F9). Type a short phrase and click **Send**;
the output should echo it from Luau. Press Esc or click × and confirm the game
gets its controls back. Repeat after restarting the resource, resizing the
window, and reconnecting. F9 `nui status` reports loaded pages and focus.
A host-side game-frame capture may omit the browser because it is composited
over the game window.

## Building an NUI-enabled client

Use `tools/build_nui.ps1` from a Rust/MSVC shell. To build manually from the
repository root on Windows:

```powershell
cargo build --release --locked -p sixm-nui-host
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "target" }
$env:SIXM_NUI_HOST_EXE = (Resolve-Path (Join-Path $target 'release/sixm-nui-host.exe')).Path
cargo build --release --locked -p sixm --lib --features nui-release
Remove-Item Env:SIXM_NUI_HOST_EXE
```

The helper is embedded in the DLL, so the existing signed updater and normal
mod install don't need a separate download. Never package a production NUI
release without building the helper first. An ordinary developer build without
the env variable intentionally doesn't launch a separate executable.

## Linux (Proton/Wine)

Under Wine a page's child window cannot be seen over the game: the game's
Vulkan output covers it, and without DirectComposition its background is not
transparent. There the helper renders each view (the shared stage, the
console and the server browser) in a window off screen, reads its pixels
through the DevTools protocol (`Page.captureScreenshot`, with a transparent
background) and sends them to the mod as PNG, with where the view lies in the
game's window; the mod draws them with egui under its own interface, the
stage below the others. A view is captured up to 30 times a second while it
changes or the player works it, and less often, down to twice a second, while
it stays the same. What a page draws in answer to input therefore shows a
little later than on Windows (about 50 to 90 ms at 2560x1440); SixM's own
pointer is drawn at once.

Input reaches a captured page the same way. While a page has the focus
(`SetNuiFocus`), the mod records the game window's messages as they leave its
queue (key presses and releases, typed characters, mouse buttons, the wheel)
and the pointer's position once a frame, and sends them to the helper (the
keys if the page took the keyboard, the mouse if it took the cursor), which
hands them to the focused view in order with `Input.dispatchMouseEvent` and
`Input.dispatchKeyEvent`: a key press comes with its key code, its `code`
from the scan code and its `key` from the character it types (with Alt held
it types nothing, as on Windows), Ctrl+A, C, V,
X, Z and Y run the editing commands, and a second click soon and near is a
double click. The page acts focused (`Emulation.setFocusEmulationEnabled`)
though its window never is. Each view has one sequence for its input and
for the scripts that change which page gets it (the shared view's focus, and
pages mounted, removed or shown), so a press and its release reach the page
they were meant for. The helper keeps what each page was handed down, and
lets go of it before anything else reaches the page: when the focus moves to
another page or load, when the page gives up the keyboard or the cursor, is
hidden or removed, when the game's window goes behind another or is
minimized, and when input could not keep up (the mod's queue or the page's
backlog overflowed). Input that arrives meanwhile is dropped. A release that
fails is tried again; a page that turns its releases down five times in a
row is unloaded, as is a page whose renderer fails. A call that has not come
back after two seconds counts as failed. SixM draws the
pointer when the page asked for one. A page that lets the game keep the input
(`SetNuiFocusKeepInput`) gets it as well, as on Windows. Not handed on: input
method editors and the page's pointer shapes.

The helper finds Wine itself. `SIXM_NUI_CAPTURE=1` turns capturing on
elsewhere (to try it on Windows), `SIXM_NUI_CAPTURE=0` turns it off.

## FiveM compatibility

The intended compatibility surface is full-screen browser resources with JSON
messages and Luau callbacks. See the [script reference](docs/modding/reference.md)
for the supported calls.
It is not a Cfx runtime: port `fxmanifest.lua` into `resource.toml`,
replace unsupported game natives/APIs, and prefer resource-relative callback URLs.
The HTTPS callback URL based on `GetParentResourceName()` also works with
`fetch`. Native Cfx resource URLs and XMLHttpRequest POST are not ported.
Neither in-world DUI textures, a Cfx loading screen, nor the FiveM C#/JS game
script runtimes are included. Browser-side JavaScript is supported.

## The built-in server browser
F8 opens the full-screen directory and first-join name setup in windowed or
borderless mode. Search names/tags, filter Story or Free Roam, and sort by
population or name. Joins still go through the certificate-pinned native client.
A mode change needs separate confirmation and applies on the next game launch.

Choose **Classic view** or type F9 `menu classic` to fall back to the native
menu. If the browser cannot initialize, the classic view is automatic. To
always use the classic view, put an empty `no-nui-browser.txt` in SixM's mod data
folder. Ctrl+Shift+F8 releases the browser if it is holding input.
SixM preloads the built-in browser as a hidden, unfocused pane, so it stays
ready for F8 during play. To avoid the idle WebView process and use the shorter
warm-reopen window instead, put an empty no-nui-preload.txt in SixM's mod data folder.

## Shared shell for built-in menus

The browser, welcome screen, and Player Guide use one HTML shell. A new screen
declares a data-menu-screen name; designate its initial keyboard target with
data-menu-focus. Load menu-kit.css and menu-kit.js before your screen scripts.
Use SixMMenu.createShell(root) with setBase for authoritative screens and push
and back for temporary pages. Back restores the control that opened the page.
Native SixM still owns focus capture; opening a subpage does not reacquire it.

Use SixMMenu.createActions for bounded route names and serialized callbacks.
Call reset when parking a page, so a late result cannot overwrite a reopened
screen. Keep gameplay actions in the native route allowlist. Share only
presentational state through the browser. assets.rs is the trusted bundle
allowlist for both built-in browser backends. Resource NUI APIs are unchanged.

In F8, Guide or controller Y opens the Player Guide. Esc or controller
B returns to the previous page without discarding an unfinished name or filter.
The normal F8 binding or close button closes the whole menu. Classic remains
available if the browser is unavailable. The F9 console is unchanged.

## Author a mod menu in Luau

Use [examples/nui_mod_menu](examples/nui_mod_menu), a regular client resource.
It includes a Lua menu builder, one generic browser UI, and a /modmenu example.
Define pages and rows in client.luau: buttons, toggles, choices, and submenus.
Handlers can return a success or error reason; the builder validates the active
page, row ID, revision and option value before calling the handler. No HTML or
JavaScript edits are needed unless you want a different theme or renderer.


### Controller navigation

SixM sends a message of shape { type: "sixm-controller", action: "up" } only
to the ready, foreground NUI pane with keyboard focus. Directions come from
D-pad or left stick; actions are up/down/left/right, accept (A), back (B),
secondary (X), and tertiary (Y). The shared SixMPad.bind(element, options)
helper handles focus, buttons, selects and text fields; pass a back callback
or a handle(action, activeElement) function that returns true if handled.
The helper never grants game-focus or network privileges. Use SetNuiFocus
as before and do not set keep-input for modal menus.

Built-in shortcuts: RB + D-pad Up for the directory, LB + D-pad Left for
the spawn menu, LB + D-pad Right for server chat. On a focused text field
press A to open the controller keyboard. In chat, X sends. F9 remains the
native keyboard recovery console. Keyboard and mouse still work.

Luau resources can use input.pad_pressed("lb+left") or input.pad_pressed("a") for local shortcuts. Check this function exists if supporting older clients.

### Personal controls

Use /rebinds from SixM chat, or rebinds in the native SixM console.
Click a shortcut's or menu action's key and press the one you want, or choose a
controller button/chord from its list. It is saved at once; if something else
had that key, the two swap. Changes are local to your SixM installation, and the
server is not sent your profile. Reset defaults brings the original controls back.
SixM does not change the base game's driving or movement bindings. Standard
text-entry keys, the left stick for menu navigation and Ctrl+Shift+F8 recovery
remain available. Editable controls apply to SixM's supplied UI and server
resources; third-party scripts can opt in via input.action_pressed(action).

### F9 console

F9 paints the regular SixM console across the top quarter of the game window.
Input and command execution still run in the native console. Page Up and Page
Down scroll back; Up and Down recall commands. Esc closes. Ctrl+Shift+F8 opens
the native recovery panel without needing the browser. You can place
no-nui-console.txt in SixM's data directory to always use the native panel.
