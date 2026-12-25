# Reserve archive push: draft source contract

Scope: completed recordings from the reserve node (server-44) only. UserIO
moved to K3s; the old receiver-initiated SSH path is unavailable and must not
bypass the firewall. This source-only proposal neither moves files nor enables
an endpoint or route in a live deployment. It does not change the old SSH
puller or the diagnostic-only PR 75. There are no dialing, speech, provider
message or account mutations. See [communications ownership](../docs/COMMUNICATIONS-ARCHITECTURE.md).

## Authorization, disabled unless explicitly registered

Reuse the existing `USERIO_INBOUND_CONNECTORS` registration and token-file
authentication infrastructure, which previously only allowed Telegram message
intake. Ordinary legacy entries keep exactly their prior behavior. The new
variant has exactly six fields: `user_id`, `account_ref`, `token_file`, `scope`
(`phone-archive-v1`), `source_node` (`server-44`), and a nonempty `peer_refs`
list of exact opaque `phone:v1:<64 hex>` identifiers. Wildcards are refused.
The declared source is authorized through the dedicated bearer registration,
not a claim about client network origin; the operator must bind the credential
to server-44 and constrain the internal transport accordingly. No owner,
service-wide, personal, SMTP, Telegram, or unbound credential can send an
archive. A legacy ingress credential is not promoted to archive authority.
The scoped archive token cannot use `/v1/messages` or generic read/write routes.

The receiver authenticates before reading the body, rejects a credential
collision with the service, personal or outbound connector token (including rotated credentials), and rechecks the exact enabled
phone account, ownership, peer binding and route before publishing. It creates
no account or route and it never forwards the archive to another host. If a
separate authorized ingress credential and exact peer allowlist do not already
exist, this remains disabled pending an explicit operator decision. No secret
provisioning or secret value is part of this PR.

## Runtime implementation

The production backend builds the locked Rust crate
`tools/userio-archive-intake` into `/usr/local/bin/userio-agentcall-archive`.
The native process handles archive framing, hashing, mount verification, file
transactions and receipts. Python only bridges the authenticated HTTP stream
and existing inbox/WAV compatibility checks; it never implements archive
publication itself. The private subprocess exchanges bounded control messages,
never the connector token. The fixture-only synthetic mount feature is not
compiled into the production image.

## Wire protocol

The existing UserIO HTTP process accepts only `POST /v1/internal/phone-archives`
with the scoped bearer, exact content type `application/vnd.userio.phone-archive.v1`
and one bounded Content-Length. No chunked framing, compression, tar paths,
client-selected URL or arbitrary filenames. The binary body consists of:

1. Four-byte unsigned network-order JSON header length, at most 8192 bytes.
2. Canonical UTF-8 JSON (sort keys and compact separators): `version=1`,
   `source_node`, canonical `call_id` UUID, `account_ref`, `peer_ref`, a `files`
   mapping for exactly the seven known existing archive filenames, and
   `fingerprint`. Each filename maps to its exact `bytes` and SHA256 digest.
   Fingerprint is SHA256 of the canonical descriptor *without* fingerprint.
   Total member bytes at most 512 MiB, each WAV at most 256 MiB, each other
   file at most 128 KiB. Duplicate JSON keys and extra fields are refused.
3. Exact byte sequences of those seven files in sorted filename order. No
   extra or missing bytes. The receiver hashes them while streaming; it does
   not load the WAV files into memory. Even a duplicate verifies incoming
   byte hashes without staging a second copy.

`agentcall_archive_push.prepare_frame(call_id, account_ref, peer_ref)` is the
compatible producer-side library helper. It reads only the fixed reserve
archive root and canonical UUID selected by the authorized local service,
validates completed metadata and existing WAV/transcript format, calculates
content hashes, and returns the descriptor, content length and byte iterator.
No HTTP URL, token, real data or automatic remote command is supplied. The
operator can wire that iterator to the approved authenticated internal HTTP
transport once its destination and identity are confirmed. The producer must
retain the original completed archive; only a confirmed receipt for that exact
fingerprint completes the transfer. Unknown delivery is reconciled using the
same immutable descriptor, never a different fingerprint or call ID.

## Durability and safety

With no strict archive registration the handler has no archive receiver and
the reserved path returns 404 before reading a body or starting the native
worker. Existing legacy Telegram registrations do not enable the archive
route. A configured archive registration with an absent/unapproved mount
still fails closed through the existing mount check.

Before native publication, after the owned active account and route have
been rechecked under the store lock, a durable claim keyed by the global call
UUID records the exact v1 user/account/peer/fingerprint in the existing
private settings table. A dedicated FULL-synchronous transaction is committed
before native install, then the ordinary SQLite policy is restored. Repeated
identical claims are idempotent; changed owner/fingerprint is denied, and an
unknown install outcome never deletes the claim. No settings or archive
writes are performed when the route is disabled.

HTTP archive readback requires both that durable claim and the exact
published v1 receipt. A missing, damaged or downgraded receipt cannot grant
native/legacy access even through a different message with the same UUID.
An unclaimed reserve message with no receipt is ambiguous and denied; existing
native non-reserve messages and the old exact two-field SSH receipts retain
compatibility. A missing v1 receipt is not reconstructed from an untrusted
request; restore only independently verified exact ownership/receipt proof
under the operator's recovery procedure.

The operator must explicitly set `USERIO_ARCHIVE_PUSH_MOUNT` to the exact
approved, persistent, writable mountpoint (the canonical archive directory
`/var/lib/agentcall/recordings` itself, or a verified persistent parent that
contains it). No default or inferred mount. Linux `/proc/self/mountinfo` must
show exactly that path, with an allowed persistent filesystem family, matching
actual device, and no intervening or nested mount under the archive root. The
receiver rejects unknown filesystems, overlay/tmpfs, read-only mounts, linked
paths, a missing/ambiguous mount record and any mount identity change before
commit. The staging directory is pinned for all member writes. A preexisting
ordinary directory on the container layer is not sufficient authority. Kernel
mount metadata proves the boundary, not PVC retention: the deployment owner
must verify that the named mount is the actual approved persistent volume, not
an ephemeral disk-backed emptyDir. There is no fallback directory.
Keep the single UserIO writer invariant and do not run the old reserve SSH
puller concurrently. The receiver serializes bounded transfers without holding
the database lock while reading the body, retains the 5 GiB reserve budget and
20 GiB free-space floor, and rejects more than the bounded archive inventory.

The staged private directory and each file are fsynced. All seven digests,
completed manifest, exact account/peer/UUID, timezone-valid finish timestamp,
terminal transcription job, transcript UUID and existing WAV frame validation
must pass before commit. Linux atomic no-replace rename installs the complete
archive and pending receipt; an existing foreign directory (even empty),
symlink, malformed receipt, or incompatible fingerprint is preserved and
refused. Files are never overwritten to reconcile a collision. No production
archive is removed.

The stable `agentcall-archive-<call UUID>` system message is inserted through
existing passive UserIO ingress semantics only after the archive is committed.
No inbound listener, auto-send or provider action is triggered. The stored
message's exact owned conversation, sender, direction, timestamp and body are
verified; the published receipt is then atomically fsynced. If publication or
receipt finalization fails, the exact same fingerprint can reconcile the same
existing archive and message without copying or publishing a second time.
An already-published but missing/deleted message is a collision, not authority
to resurrect it. Return 202 when newly finalized, 200 for exact already
published duplicate; responses contain only static booleans or static error
codes, never identifiers, paths, credentials, transcript or raw exception.

## Acceptance and handoff

Run only offline synthetic tests in the PR. They exercise the real HTTP
handler in memory and over synthetic loopback HTTP, simulated disk and mount
metadata (no actual mount operation), actual local atomic no-replace rename,
exact token/account/peer boundaries, hashes and retries.
No live transfer is claimed. Before any rollout, the K3s owner must establish
approved internal TLS/routing, credential binding, exact account and allowed
peer refs, existing mount ownership, single writer, and rollback. Do not
restore SSH, open firewall rules, expose a public unauthenticated route,
change the old Docker service, or read actual recordings for development.
