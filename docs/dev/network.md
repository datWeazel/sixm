# Network contract

[Architecture](architecture.md) · [Run with bots](building.md)

At `bf691ce`, [proto.rs](../../crates/larp-net/src/proto.rs) defines **protocol 11**, ALPN `sixm/9` and default UDP port **30120**. ALPN identifies the transport negotiation, not the application version. [The client](../../mods/sixm/src/update.rs) and [network crate](../../crates/larp-net/src/lib.rs) both declare **BUILD 192**. A build is a release number, not a protocol revision.

## Admission

1. The client connects over QUIC. [TLS](../../crates/larp-net/src/tls.rs) checks the server certificate fingerprint when a pin is supplied. Player identity is separate.
2. [The client](../../crates/larp-net/src/client.rs) opens a bidirectional stream. `Hello` includes name, public key, protocol and optional build and capabilities. [The server](../../crates/larp-net/src/server.rs) refuses a different protocol in either direction. It also checks names, capacity and build policy.
3. A build below `min_build` or an unreported build can prompt a warning or refusal (`old_builds`). The [server CLI](../../apps/sixm-server/src/main.rs) defaults to the network crate build and `warn`. A zero minimum disables this build check, not protocol matching.
4. `Challenge` carries a fresh nonce. `Proof` signs it; the server verifies against the claimed public key. Use the key for continuity, not the display name. The server can recognise a returning key within its lifetime.
5. `Welcome` establishes the ID, visible players, world, initial objects, resource references and negotiated feature data. `fill_welcome` queues excess objects as subsequent reliable updates. Do not assume the first snapshot is the complete object set.

## Two delivery paths

**Reliable:** the main stream carries JSON messages prefixed by their byte length as a little-endian unsigned 32-bit integer. Resource references identify bundles by name and hash. A cache miss triggers `Fetch`. Bundle hashing covers name, script order, paths and contents. Above the inline threshold a separate unidirectional stream carries the bundle, so ordinary messages need not wait for it.

**Unreliable and unordered:** packed datagrams carry transient information such as state, poses, voice and radio. [feed.rs](../../crates/larp-net/src/feed.rs) ranks updates per observer; [outbox.rs](../../crates/larp-net/src/outbox.rs) budgets delivery. Do not depend on every intermediate sample arriving or on an ordering between streams and datagrams.

## Visibility and authority

Players start in zone 0 after a full departure. Only a connection taking over a still-held place inherits its zone; resources can then move a player. A zone change looks like departures and arrivals. The [bundled chat resource](../../apps/sixm-server/resources/chat/server.luau) assigns story players to zone 1 and can temporarily isolate a story scene. This is resource policy, not an extra protocol. The server can show separate list entries without running two simulations.

An object's zone follows its owner. The server tracks ownership; a client simulates its assigned objects. When the owner leaves a zone, `give_up` can transfer an object to an eligible peer in the old zone or remove it. Check owner changes before interpreting gaps in an object's history. Relevance is not a zone boundary: the server uses a 400 m relevance radius and a one-second far update interval for state. Voice has separate range checks.

## Limits worth testing

| Scope | Bound at this revision |
| --- | --- |
| Hello / ordinary reliable body | 4 KiB / 1 MiB |
| Resource file paths plus text, per bundle | 6 MiB |
| Inline bundle threshold / separate bundle message ceiling | 768 KiB / 12 MiB |
| Pose / voice payload constants (`MAX_POSE`, `MAX_VOICE`) | 1,100 / 400 bytes |
| Vehicle appearance parts | 64 |
| Per-player object, shared NPC and parked-car limits | 16, 96 and 96 respectively |
| Same resource files sent to one connection | At most 4 times |

See `proto.rs` for encoding limits and `server.rs` for ownership and resource counters. File totals and encoded JSON sizes are different measurements. For compatible extensions, exercise old readers and missing optional fields as in the protocol tests.
