# Working notes by status

At `bf691ce` ([build 192](../../mods/sixm/src/update.rs), [protocol 11](../../crates/larp-net/src/proto.rs)), these are the places to start.
Old line numbers, engine observations, test totals and measurements belong to their original builds. They are not current test results.

## Still useful

- [Appearance variants](../appearance-variants.md): the [outfit code](../../mods/sixm/src/outfit.rs) handles equipped items, variants and named presets. Matching keys do not prove matching visuals.
- [Traffic checks](../traffic-qa.md): both test names still exist. The bundled replay has its own limits; the original four routes are historical comparisons.
- [Vehicle design](../vehicle-replication-system.md): still a proposal. For actual binding decisions see [vehicle binding](../../mods/sixm/src/vehicle_binding.rs), not the proposed seat table.
- [World](../world/README.md), [animation](../animation/README.md) and [vehicle engine](../vehicle-engine/01-body.md): research and validation plans, not a list of shipped features.
- [Update controls](../UPDATES.md): a user guide, not a release log.

## Archived reports and earlier proposals

- [Build 41 guard list](native-crash-guards.md): For the current set, see the [installer](../../mods/sixm/src/crashfix.rs), including the vehicle lookup guard.
- [Build 42 dispatch boundary](vehicle-boundary-followup.md): The [guard definitions](../../mods/sixm/src/native_guards.rs) still include both `BOUNDARY_AT` and `SECOND_VEHICLE_AT`.
- [Build 43 motion](vehicle-motion-followup.md): The [guard definitions](../../mods/sixm/src/native_guards.rs) retain `MOTION_ENTRY_AT` and `MOTION_AT`.
- [Build 44 part physics](vehicle-part-physics-followup.md): See `PARTS_AT` and `STEER_AT` in the current [guard definitions](../../mods/sixm/src/native_guards.rs) for the two paths.
- [Build 45 collision and retirement](collision-retirement-followup.md): See `COLLISION_AT` in the [guard definitions](../../mods/sixm/src/native_guards.rs) and `collect_retired` in [puppets.rs](../../mods/sixm/src/puppets.rs) for current cleanup.
- [Build 46 task ordering](task-lock-watchdog-followup.md): [Task dispatch](../../mods/sixm/src/native_task_order.rs) retains the native, registry, then entity lock order. This does not explain every stall.
- [Build 73 contact surface](crash-contact-26ea7a.md): The [guard definitions](../../mods/sixm/src/native_guards.rs) still distinguish a missing surface (`CONTACT_EMPTY`) from a valid contact.
- [Build 92 traffic](traffic-replication.md): The [world plan](../world/README.md) carries the goals forward. The [wire format](../../crates/larp-net/src/proto.rs) now includes a seat parent, not just a model.
- [Build 93 redesign](vehicle-replication-redesign.md): The [vehicle design](../vehicle-replication-system.md) supersedes this draft. The [server](../../crates/larp-net/src/server.rs) now checks player sequence numbers and seat parents.
- [Build 99 migration](netcode-overhaul.md): Use the [world plan](../world/README.md) and [vehicle design](../vehicle-replication-system.md) for design goals; the [server](../../crates/larp-net/src/server.rs) defines actual relay rules.
- [Paint investigation](vehicle-paint-sync.md): The local-only conclusion is obsolete. See [paint and fitted parts](../vehicle-paint-sync.md) for the network paths.
