# M15b76

- Server sounds in stereo: SPEAK flag 4, 24 kHz left/right, 10 ms packets, own ring (np_wide.h). Left and right follow the camera.
  Voices are untouched. Game side and bridge must both be M15b76: an older game side plays voices but no server sounds.
- A script that asks for a second text right after the first gets the PS5 keyboard again (KiwiRP: first name, last name).
- FiveM resources run (bridge fivem.rs): answered from what the bridge knows (us, other players, their cars, our camera).
  Not there: street cars, rays, IsVehicleSeatFree, map blips (0). All 11 KiwiRP bundles start on a PC.
- Name plates over other players are on by default (they needed "pnut_tags" in switches.txt); "no_tags" turns them off.
- label.set / label.clear: scripts' words in the world (CMD 74, np_label.h/.inc): the nearest 6, 24 letters each.
- ped.ragdoll(ms, {push}) works through GIVE_PED_NM_MESSAGE (0x7051b20), with PC's limits and refusals.

# M15b75

Game side
- The Leonida menu is left out (make DUO_MENU=1 brings it back). Image end 0x6e944 instead of 0x117d24.
- The script host (ps5port) runs beside FasterMP: 5 ms a frame online, 12 ms alone.
- CMD 72 / report 0x6f: one game function for the bridge. Only a bridge on this PS5 may ask (checked by its address).
- Freeze, invincible, screen effects and filter are taken back when the bridge is quiet for 90 frames.

Bridge
- New for server scripts: weapon.current, ammo.count/fill, car.door/doors/horn, ped.set, screen.effect/effect_stop/filter (natives.rs).
- Markers, seats, animations, cameras, placed peds, health and looks work on every server whose scripts use them, not only XEL's.
  caps.txt still takes any of them away. fx.car is on by default.
- Cars the server makes for our player appear without `--pnut cars`.

Checked on a PS5 (2026-12-18, private server)
- Works: joining, body, teleport; weapon and ammo read, ammo refill (75 -> 80, as the HUD); freeze (same place after a push); invincible
  (health unchanged through a beating); server car, seat, boot open/shut, horn.
- A driver's own door does not stay open.
- Works on a plain server: marker, camera, health, screen.filter; freeze straight after a teleport. Bridge gone: all taken back after 3 s.
- Script mods (4) beside FasterMP: ~29 frames/s, 28 mod ticks/s, mods menu holds the pad, server functions still answer.
- Not checked yet: anim on a plain server, taking the filter back when the bridge dies ; 20-minute run, EU server.
- Later the same day: server sounds (sound.*) clean and by distance; noclip exactly 12 m/s; screen effects DO work: the game drops them
  while its idle camera shows (nobody touching the pad). The mic stays closed without --ps5-voice (SPEAK flag 2 = sounds only).

Late 2026-12-18 (LeonidaLoader-M15b76c.elf, sixm-bridge-ps5-195-b76h.elf)
- Panels, name plates and labels are drawn in the game's font on every server (plates after PNUT's M20).
- Our own on-screen keyboard: the game keeps running while typing. `--ps5-keyboard` brings Sony's back.
- The game reports where the server's empty cars stand (0x70, PNUT's report), and the bridge tells the server. Before, KiwiRP took a
  rented car for lost and made it again every 12 seconds.
- car.key_locked, car.unlock_keys. Unlocking a really locked car is not tested.
- KiwiRP's text menus (kiwi.rs, kiwi_ps5.luau): open at once, pad button names, dealer, station and Vehicle screens. D-pad right opens
  the Vehicle menu while the car rolls.
- Checked on a PS5 on KiwiRP: garage, rental, driving, Vehicle menu, GPS (log and screenshots); dealer (tried by the project owner).
  Not tried: the gas station screen.
- The loader does not load twice in one GTA session: a new loader needs GTA restarted; a new bridge does not.
