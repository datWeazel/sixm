# Playing together

[First join](getting-started.md) · [Commands](commands.md) · [Troubleshooting](troubleshooting.md)

## Find each other

Press **T** to chat. Enter sends; Esc cancels. **/** starts a command.
Up and Down recall sent lines; Page Up and Page Down scroll; Tab completes
a command or inserts a player's `#id`, and `/help <command>` explains one. Plain chat
goes to everyone. Use `/near hello` for people within 40 m in the same
zone or `/w #12 hello` for player 12. Whispers still pass through the server.
To see each player's ID by their name in chat (`Ann #5: hello`), tick
**Settings > Players > Show player IDs in chat** while on a server. It's
off at first, saved, and shows at once, on lines already there too.

Press **Backtick** to toggle the player list or use `/roster`. Find your
friend's number. If `/players` shows them but the roster doesn't, compare
the zones in `/players` and game mode. When you're both visible, try `/tp #12`. This puts
you **near** them, not in their car. A long move (150 m or more), and a
switch from one server to another, goes through the sky: the view rises
above you, crosses over and drops back onto you, with the game's own
switch sounds; under 1 km it only goes partway up. A server's admin can turn that off with `skycam off` in
F9: the view then holds still and cuts to them at the other end. Wait for a fresh position and for
them to be alive and on the ground. Use the number if names are ambiguous.
A name prefix must match just one visible peer. A recent old number can
follow the same player to a new number only while they are visible in
this connection. If alone in Story Mode, check the roster hint. To switch,
select a Free Roam server and confirm the mode change.
`/blips status` checks nearby player markers.

A name with spaces or `/tp player #12` still means a visit. An admin
move needs two explicit IDs or selectors, such as `/tp #12 @s` or
`/tp @a @s` (`@a` only first, `@s` only second). Use Tab to choose by name.

On a server in free roam, the pause menu and the map don't stop the game:
traffic, people and other players keep moving behind them, and you can
still be hit. Offline and in Story Mode they pause as before.

Free Roam hosts can limit new traffic and pedestrians. Cars already there
leave naturally. Story Mode uses the game's normal amounts.

These controls assume the server runs the corresponding supplied resources.
A host can choose a different chat, for example, or no spawn menu at all.

## Your saves

Free roam keeps a save of its own, so playing online doesn't change your
story. Story Mode shows your own saves as always. The console command
`save` says which save free roam uses now. `save new` starts free roam
afresh the next time it loads, and `save own` starts it from a copy of
your story.

## Talk nearby

On a voice server, close menus, keep the game in focus and **hold N**
to speak. Release to stop. Voice and noise suppression default to on.
`/voice` opens the voice controls. The supplied
[distances](../../apps/sixm-server/resources/voice/resource.toml) are
8 m for `/voicerange whisper`, 30 m for `/voicerange normal` and 60 m
for `/voicerange shout`. Even a whisper is audible to others in range.

To talk through another microphone than Windows' default, choose it under
Settings, Voice chat, **Input device**. It's kept for every server.

Use the roster's mute control or type `voice mute 12` in F9. Undo with
`voice unmute 12`. Mutes are for this session. `voice off` in F9 saves
a preference to stop voice altogether; `voice on` restores it.

## Cars, passengers and clothes

- **F3 → Vehicles**: choose a category and a vehicle. Or send `/car` in
  chat. The stock car script replaces your previous car on a successful
  new registration. Registration is not a guarantee the game has created
  it. Wait at least three seconds before requesting another. Use **Remove
  my vehicle** or `/dv` to remove it.
- To ride along, get out of your own vehicle, stand beside another
  player's vehicle and press **H** with a free passenger seat. If the
  climb-in stalls, press H again on the same vehicle after about half a
  second. The second press can put you straight into the seat.
- On a server, a crash doesn't cut to the crash camera: the camera stays
  behind your car, so a race goes on. Your own cinematic view (the
  cinematic camera button) still works. Offline and in Story Mode the crash
  camera shows as before.
- On a server, the game doesn't slow time: not while you hold down on the
  D-pad (the quick menu for the cinematic view, markers and the camera) or
  right on the D-pad, not when a game script asks for slow motion, not for
  focus (L3 and R3), which still works otherwise, and not when you die
  (Wasted). The world, and every other player, keep moving at full speed.
  Offline and in Story Mode time slows as before.
- When another player kills you, the kill feed says who (`Ann killed you`,
  or `You died` with no killer), and the one who killed you sees
  `You killed <name>`. The view then turns to your killer, head and
  shoulders with their name above, and follows them for about 4 s, back to
  your own view before you respawn. It doesn't show in Story Mode, during a
  sky camera move, or when your killer left or is too far away to be here.
  On a busy server, whoever is shooting at you, and your killer, have their
  character made before other players near you, so you see them sooner.
  `killcam off` in F9 turns it off (saved); `killcam test` shows the nearest
  player.
- **F3 → Characters** offers character models. Choose **Be yourself again** or
  `/ped reset` to go back. The stock menu changes the model, not individual
  garments. SixM reads the clothing you wear and sends changes to other
  compatible clients. F9 `outfit` inspects yours; `outfit 12` inspects
  player 12's data. Neither changes your clothes.

### Barber shops and salons

In Free Roam, follow the game's prompts to sit down and choose a cut.
SixM sends hair and facial hair changes with your outfit.

## Controls

On Windows you can use the keyboard and controller at the same time.
After using a controller, keep steering with it and press C for the
right trigger, for example. WASD and IJKL move the left and right sticks,
Z/C press the triggers and the arrows press the D-pad. Enter/Backspace
and X/Y are A/B and X/Y, Q/E the shoulders, F/H the stick clicks and
Esc/Tab Menu/View. A held direction takes over just that axis; release it
or press both directions to return to the stick. With several pads the
keys go to one only. SixM shortcuts still use the real controller.

[Default SixM bindings](../../mods/sixm/src/keys.rs), not the game's
driving controls. On a controller, hold the indicated shoulder button
and press the D-pad direction. A dash means no default.

| Action ID | What it does | Keyboard | Controller |
|---|---|---|---|
| `menu` | Server browser | F8 | RB + Up |
| `console` | SixM console | F9 | — |
| `ride` | Passenger seat | H | RB + Right |
| `spawn` | Vehicles and character models | F3 | LB + Left |
| `chat` | Chat | T | LB + Right |
| `command_chat` | Start with a slash | / | — |
| `roster` | Player list | Backtick | RB + Down |
| `talk` | Hold to talk | N | — |
| `up` | Move up | Up | D-pad Up |
| `down` | Move down | Down | D-pad Down |
| `left` | Move left | Left | D-pad Left |
| `right` | Move right | Right | D-pad Right |
| `accept` | Select or confirm | Enter | A |
| `back` | Back or close | Esc | B |
| `secondary` | Second action, e.g. refresh | R | X |
| `tertiary` | Third action, e.g. confirm a mode switch in classic view | M | Y |
| `page_up` | Previous page or tab | Page Up | LB |
| `page_down` | Next page or tab | Page Down | RB |
| `hotmic` | Hot mic on or off | — | — |
| `voicemap` | Voice range map: who is around you and inside your voice range | F11 | — |

On a fresh Neo launcher profile, use **Home** for the browser and **F8**
for the console. In the console, type a command such as `players` and
press Enter. Up/Down recall commands and Page Up/Down scroll. Esc closes.
**Ctrl+Shift+F8** opens the recovery console regardless of your binding.

## Set up a wheel and pedals

Open **F8 > Settings > Wheel setup** in the native interface. Choose
**Try simulated devices** to practise, or **Set up my wheel** to read
connected controllers. The wheel and pedals can use different USB ports.
Keep the game window in front. The settings load automatically, but the
preview starts only when you ask. Closing the page stops it.

Centre the wheel and release all pedals. Choose **Start guide**. Hold
each position and select **Next**: left, right, centre, gas, brake, clutch.
Release the previous pedal first. If two bars move together, choose the one
that follows your pedal. A sleeping, unused controller will not reset you. Skip the clutch if you do not have one.
Enter the rotation shown by your wheel software. **Finish and save** keeps
these settings on this PC. Practice edits are discarded when you leave.

Under **More**, adjust the steering range, dead zone and curve, check every
axis, or bind buttons and keys. Release, press and release a pedal before
checking its bar. Inversion follows the two stops. Shared gas and brake
use one resting position and opposite ends. Use **Save changes** after
manual edits.

To drive, tick **Drive with the wheel (early version)**, close settings, get
into a car on a server, press gas and brake once and release both. Keyboard
and controller keep working. Under **More**, a wheel button can be given a
controller button; each is off until you choose one. There are no gear
changes yet.

Force feedback is a trial and off until you test it. It only pulls the wheel
to the centre, above about 45 km/h (28 mph) and more with speed. Set a low
limit in your wheel's own software first and keep its off switch in reach.
Choose a strength and **Prepare direction test**, close settings, park, centre
the wheel and release the pedals. Press **Ctrl+Shift+J** and take your hands
off. The wheel gets several gentle pulls to both sides and SixM measures them,
which takes 10 to 30 seconds. When it stays still, press **Ctrl+Shift+Y** if it
moved by itself, or **Ctrl+Shift+N** if you touched it. If a pull didn't move
the wheel as expected, force feedback stays off and the page says why. **Esc**
stops it at any time. The test is needed after every start.

If the wheel swings far out at speed or stays at its end, force feedback
switches off until you test it again. Steering keeps working.

While wheel driving is on, SixM writes a test log on this PC: product codes,
calibration, wheel and pedal values, button numbers, speed and direction. No
names, keys, addresses or places. **Show test log** opens its folder. Nothing
is sent. Switch driving off to untick **Record a test log**.

**Copy report** puts product codes, control counts, driver ranges and the
guide's observed movement on the clipboard. **Save report** writes the same
information to `wheel-report.json` locally. Zero product codes mean unknown.
Nothing is uploaded. Never share `wheel-local-v1.json`: it contains local
device IDs and keys.

If bars are missing, check USB connections and return to the game window.
A failed device is skipped. Axes without a usable range are listed but
cannot be bound. Other controls keep their original numbers. A frozen driver can look like a held pedal.
After reconnecting, release, press and release again to check the pedal.

## Change a binding

1. Use `/rebinds` in chat or `rebinds` in the console. In the graphical
   settings panel click a key, then press the new key; Esc cancels the
   choice. Pick a controller button or combination from the controller
   list. Changes save immediately. Read the note: a conflicting action
   can swap bindings or lose that binding.
2. **Unbind** removes a key. Browser, console, confirm and back must each
   retain at least one binding. Use **Reset all to defaults** then
   **Yes, reset** to restore the defaults.
3. Or type `bind` in the console to see current assignments and
   `bind chat U` to change one key. Use the action IDs above. The console
   rejects conflicts instead of swapping. Try `bind talk Mouse4` for a
   mouse side button. Only talk accepts the extra mouse and modifier keys.

Browser and console keyboard shortcuts must be F1–F12, Home, End, Insert
or Delete. Use non-typing keys for navigation, confirm, back and paging.
SixM stores the choices locally in `bindings.json`. Individual resource
interfaces can also have fixed shortcuts, like Backspace in the stock
spawn menu's keyboard fallback.
