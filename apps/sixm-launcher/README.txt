FASTERMP FOR WINDOWS | FIRST-TIME INSTALL
========================================
(FasterMP was previously called SixM.)

FasterMP is a mod, not the game. Before you start, make sure your runner
(LarpCity, VODKA, larp-amd, MiniXS, Darner, ReVIctory, OceanDrive...)
can launch your own local game files. The FasterMP launcher includes
the host bridge, installs both required DLLs automatically, and does not
install LARP or download the game. No separate host download is needed.

1. On GitHub Releases, download SixM-Windows-Launcher.zip from Assets.
   Do not download "Source code (zip)" or the server ZIP to play.
2. In Downloads, right-click the ZIP and choose Extract All. Open the
   extracted folder. Keep launcher.bat and sixm-launcher.exe together.
3. Close the game and your runner if either is open. Double-click
   launcher.bat (or sixm-launcher.exe) in the extracted folder. The FasterMP
   Launcher window opens and lists the runners it found.
   Pick yours and press PLAY, or INSTALL ONLY to play from your usual
   launcher. MODS FOLDER opens the folder FasterMP went to. Every option
   below (--check, --setup, --list...) still works from a command prompt.
4. Without the window (launcher.bat --setup in a command prompt), the
   launcher looks for the runners on this PC by itself: in
   AmericasLauncher's and the VODKA launcher's settings, and in the
   folders around the launcher. If it finds several, it shows a numbered
   list: type the number of the one you play with. If it finds none,
   paste the full path to your runner's folder (or its program:
   larp.exe, vodka.exe, victory.exe...). In the window, "+ Add runner"
   takes the runner's program or any file in its folder. Your pick is
   remembered. If asked for the game, paste the full path to
   game_scarlett_master.exe. Right-click a file in File Explorer and
   choose Copy as path if you're not sure what to paste.
5. Once in the game, press F8 to open the FasterMP server browser. Pick
   Free Roam or Story Mode and choose Join. If asked, enter a character
   name and follow the on-screen setup.
   On Neo, new profiles use Home because Neo already uses F7 for its camera.
   Existing custom bindings are preserved.

YOUR RUNNER
-----------
The launcher puts sixm.dll and sixm_host.dll together in the mods folder
your runner reads first, so the game gets FasterMP however you start it.
  LarpCity, larp-amd, dilih,     the mods folder beside bin\ (or beside
  Frontier, Nerr, Neo, MiniXS    larp.exe): start from any launcher
  VODKA                          its extra mods folder if you set one,
                                 else mods beside vodka.exe
  Darner, Jaxe                   the mods folder beside the program
  OceanDrive, kilo-nvidia,       %LOCALAPPDATA%\victory\mods
  FoxHound
  ReVIctory                      %LOCALAPPDATA%\revictory\mods. Start
                                 from the FasterMP launcher: ReVIctory only
                                 loads mods when told to, and its own
                                 launcher doesn't tell it
  CNF Larp, Gimzzy               no mod loader: FasterMP can't run on these
  Any other runner (LMB, new     the mods folder beside it that already
  forks)                         holds mods. Install only: start it the
                                 way you always do, with mods turned on
To use your usual launcher (AmericasLauncher, the VODKA launcher...),
run launcher.bat --install-only once, then play from your launcher as
always. Run it again (or just launcher.bat) to update FasterMP.
AmericasLauncher's own FasterMP installer uses the same two files in the same
folders: the FasterMP launcher updates that copy, it never adds a second one.
VODKA: Play here starts the game through VODKA's own launcher (its Quick
Play, VODKA 0.7.2 or newer), so your VODKA settings (resolution,
upscaler, frame rate...) apply. That needs VODKA's saved settings to name
the same vodka.exe, game and mods folder; otherwise, or when you chose your
own save or cache folder here, or VODKA's launcher is older, it starts
vodka.exe itself.
launcher.bat --list shows every runner it found and what it knows about
each. --runner "C:\path\to\vodka.exe" picks one for a single start.

NEXT TIME
---------
Use the same launcher.bat to play. It checks for the latest signed FasterMP
build before starting. You don't need to download a new ZIP every time.
Your existing saves and shader cache are left alone.
Neo defaults to its own installation's data/cache and an isolated FasterMP
profile. Explicit custom profile paths remain in effect. Do not point Neo
at the regular Larp shader cache: their cache formats differ.

The host is embedded in sixm-launcher.exe and verified before installation.
The launcher installs it where the runner's native DLL loader scans, repairs
an earlier duplicate that would hide it, and backs up changed files. The
FasterMP client remains in the Mods folder printed by the launcher. No runner
executable is patched. Runners that already supply FasterMP's complete API can
initialize the client themselves.

ADDING EXTRA LARP MODS
---------------------
Double-click Open Mods Folder.bat (or run launcher.bat --open-mods).
Copy trusted, compatible LARP mod DLLs directly into the folder that opens,
next to sixm.dll. Don't put ZIPs or nested mod folders there. Then run
launcher.bat again with the game closed. It enables that folder for LARP.
If you use a custom profile, pass the same --profile to both commands.
To use your own folder for a launch, pass --mods-dir "C:\path\to\mods"
to both commands. This doesn't move your existing mods or change saves.

IF IT DOESN'T WORK
------------------
- "Extract the full ZIP": use Extract All first; don't run it from the ZIP.
- "Close LARP" / "still running": PLAY needs the game closed first.
  INSTALL ONLY works with it open, but nothing changes in the running
  game: the verified new files wait beside the old ones (sixm.dll.new,
  sixm_host.dll.new) and go in together at the next PLAY or INSTALL with
  the game closed.
- "Something still has the old sixm.dll open": the verified new build
  waits beside it (sixm.dll.new) and goes in by itself at the next PLAY
  or INSTALL. If it keeps happening, restart the PC.
- Wrong game or runner: open the extracted folder in File Explorer,
  type cmd in the address bar, press Enter, then run launcher.bat --setup.
- No F8 menu: confirm the game started from launcher.bat and check the
  command window for a path, download or installation error.
- The printed startup log (sixm-host.log) reports missing clients,
  unsupported title builds and initialization failures. A runner must load
  native DLL mods; CNF Larp and Gimzzy don't. The original API-enabled
  FasterMP runner continues to use its existing client initialization path.
- "Older copy, not loaded": a sixm.dll in a folder your runner reads later
  is never loaded (the first folder wins). You may delete it.
- To check the selected paths without installing or playing, run
  launcher.bat --check from that same command window.

MANUAL MOD ZIP (IF YOU ALREADY KNOW YOUR MODS FOLDER)
----------------------------------------------------
The current manual package contains BOTH sixm_host.dll and sixm.dll.
With the game closed, back up old copies and copy both DLLs together into
your runner's mods folder (see YOUR RUNNER above).
Keep one active host copy; an older copy in an earlier scanned folder can
hide the new one. Restart with mods enabled. API-enabled custom runners
must use that same folder as LARP_MODS. If unsure, use the launcher above.

BUILDING THE LAUNCHER
---------------------
Run tools/build_launcher.ps1 in an MSVC developer shell. It fetches and
hash-checks the pinned host, or accepts -HostDll for an existing verified
build (-Offline avoids downloads). Release builds require an embedded host;
the packaging script verifies it. apps/sixm-launcher/host-source.json links
the exact host source commit. No host binaries are stored in Git.

Official releases: https://github.com/traidy2222/FasterMP/releases
