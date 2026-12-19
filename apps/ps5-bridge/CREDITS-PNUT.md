# Credits: PNUT

Parts of this tree are ported from PNUT's The Block bundle, 2026-12-17
(Leonida Duo fork branch m18 `netplay.c`/`np_hit.h`/loader SWING relay, and the
`apps/ps5-bridge` patch `theblock-vs-upstream.patch`). They were read, then
rewritten by hand here; no file was copied as is. Each port is off by default:

- Duo (switches.txt): pnut_hits, pnut_world, pnut_density, pnut_tags, pnut_cars, pnut_swings, pnut_guns
- Bridge (`--pnut` words): hits, world, cars, swings, punch, gate, mode, summon

The original work is PNUT's; the licences of the projects they build on stay as they are
(FasterMP: GPL-3.0-or-later, see its LICENSE. Leonida Duo is based on OpenLeonidaLoader, a reconstruction of AlexZero's
LeonidaLoader; we have found no licence from the original author, see README-OpenLeonidaLoader.md).
