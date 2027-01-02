# Native current user-owned Gmail IMAP source

This default-off candidate covers the current `/v1/gmail/accounts`
enrollment, which is really the existing user-owned `connect_imap` path
(`provider=email`, account ID derived from exact owner, host and mailbox).
The older named Himalaya role configuration is distinct and remains
unmodified.

The native supported subset is the fixed `imap.gmail.com:993` host,
canonical selected mailbox/account/owner, ordinary ASCII IMAP LOGIN,
explicit TLS with the existing pinned rustls 0.23.49 standard ring
verifier, and one bounded read-only session: CAPABILITY, LOGIN, EXAMINE
INBOX, UID SEARCH ALL, exact UID FETCH (BODY.PEEK[]) and LOGOUT. It requires
positive UIDVALIDITY plus READ-ONLY, checks exact UID ownership of the
literal before returning RFC822 bytes, and never mutates the mailbox.
Unknown/ambiguous replies, changed UIDVALIDITY, unexpected literal,
foreign UID, oversized message or malformed input fail closed.

The existing connected-worker plan is preserved: 25 recent messages on
initial/reset import, at most 100 later UIDs, UIDVALIDITY-sensitive cursor.
This returns observations and a candidate cursor only; no MIME/ingress
receipt, storage, mark-read or cursor update occurs.

The selected private source now retains the exact configured owner,
same-store email slot, account/reference/display and current
`source_cursor:<account>` preference. It reuses the same protected default
ConnectorSecrets root and same-open no-follow leaf custody as native MAX,
validates the complete modern Gmail record, and rechecks it before/after
each IMAP command. The explicit legacy OpenSSL CA contract uses
`SSL_CERT_FILE` for a protected certificate-only file beneath `/etc/ssl`
and `SSL_CERT_DIR` for a protected proved-empty directory. Both paths and
descriptors remain retained and rechecked, no default roots or unproved
alternate trust sources are added. Deployment must explicitly select an
equivalent intended trust bundle; defaults/custom unsupported layouts
remain unbound, not a bypass.

The protected read source uses the existing pinned mailparse decoder to
parse ordinary plain, HTML and supported multipart text, the existing
visible-HTML and IMAP-body pure normalization, and exact modern message
IDs/subject/sender/date/reconciliation. Unsupported or ambiguous MIME
fails the observation instead of advancing its cursor. It retains the
exact prior cursor, parsed rows and proposed cursor in a private selected
observation, rechecking the cursor and source again. This is not a
durable complete ingress receipt. The selected observation invokes
the held-transaction ordinary message-row stage with exact
modern `provider=email`, source/account, canonical sender conversation
key (legacy persisted `peer_id` may be empty), UIDVALIDITY/ordered positive
UIDs and exact prior/candidate cursor. The actual row insert/replay and
full readback are guarded by a savepoint; changed writer account/display,
direct conversation scope, cursor or retained source rejects the stage
before release. Modern legacy IMAP publishes no attachment descriptors:
explicitly attached multipart parts are excluded from the canonical body;
attachment-only multipart messages publish the legacy empty-body fallback.
Raw MIME attachment presence remains private observation evidence, not a
stored descriptor. Row-stage evidence does not move the cursor. The separate complete nonempty text-page caller supplies the
actual direct conversation kind to the shared first-contact authority:
deterministic canonical ID/key and stored identity/reply rule, or exact
same-account explicit address alias only. It stages the full message,
conversation/contact/workspace effects and cursor CAS in a held savepoint.
The private selected-slot runner commits complete pages on the retained
activated writer and consumes the exact post-commit readback before reporting
counts. Scheduler/operator activation remains separate. An actual sealed
initial or changed-UIDVALIDITY empty mailbox commits only its canonical
positive UIDVALIDITY:0 preference and exact postcommit receipt; subsequent
empty observations are no-ops. Unsupported MIME never advances its candidate. Standalone
nonmultipart attachment/binary repr and related/unknown MIME roots still refuse.

Independent Python fixtures exercise the actual legacy poll worker and
stdlib IMAP parser using a synthetic byte stream only. Rust tests use
the same outgoing command and response fixture and synthetic certificate
only; no live provider, credential, trust path or mailbox is accessed.

```sh
cargo test --locked --manifest-path rust/userio-read-store/Cargo.toml --features gmail-native-imap
```
