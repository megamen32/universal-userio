# MAX ordinary read adapter (next version, not activated)

This crate ports the ordinary read projections of `channels/max.py` to Rust.
It does not own, open or authenticate a provider session, make network calls,
send/acknowledge or store messages, or advertise a connector capability.

The already-established transport implements `ReadTransport::history(peer,
backward)`, returning decoded provider rows or its original error. The caller
supplies the already-selected peer and the established client's normalized own
sender ID. The output is language-independent JSON with the legacy SDK fields:
stable 48-bit SHA-256 reference ID, exact text/sender, UTC ISO-8601 datetime
(or null), outgoing flag and unchanged optional-media defaults. History
preserves provider order and the legacy default/slice behavior; exact reference
lookup reads history once and returns the first matching row or absence.

`project_catalog` accepts existing resolved titles and raw chat rows; account
discovery and contact requests are not implemented here.

Ordinary identity and display fields support JSON string, integer, boolean and
null values. Time and unread conversion accepts ordinary integer-compatible
scalars; arbitrary Python object repr, float-valued identity/display fields,
and exotic integer lexemes are not ported. They are explicitly refused rather
than guessed. This boundary is not a replacement for the existing admitted
UserIO connector contract; an integration must bind the same account/peer,
normalize the existing result/error envelopes and prove parity before
activating it. No current release changes are made.

The fixed native `bound_history` adapter implements the existing ReadTransport
over a separately provided, already-admitted peer-bound MAX read client. It
snapshots only the admitted account/peer and established own-sender display context,
rechecks them before any effect, clamps backward exactly like the existing
ordinary history client, requests no forward messages and leaves the latest
marker to that bound client. Its native SDK history/reference functions call
the existing projection without constructing a session or scope. The actual
native MAX client binding is still absent; the adapter cannot activate it,
change permissions, or fall back to another client.

The fixed native `bound_catalog` adapter composes the existing SDK catalog
projection with one already-admitted logical catalog read at count 50. It
requires explicit account-level catalog scope independently of history
permission, rechecks it before effect, and accepts only already resolved
title labels with provider-ordered rows. Existing marker ownership and
participant-name resolution remain in the bound client; no new native
contact discovery or account/session selection is added. Real client
binding remains unactivated.

The separate `max_wire` prototype encodes the actual MAX Web version-10
header and MessagePack body and decodes bounded raw LZ4 blocks, retaining
numeric extension 1 without lossy JSON number conversion. It uses pinned
`rmp` and independently generated synthetic legacy frame fixtures. The
decoder is deliberately bounded (4 MiB, 100000 entries per container, 128
nested levels, 200001 aggregate declared nodes). It preserves ordered map entries, not Python's final
duplicate-key/equality semantics. This is a wire-level prototype only:
the WebSocket, SOCKS/TLS, INIT/LOGIN, sequence/dispatch, existing scoped
client and durable receipt binding are still separate required work.
No existing transport selects this codec.

Focused synthetic Rust tests:

```sh
cargo test --locked --manifest-path rust/userio-max-adapter/Cargo.toml
```
