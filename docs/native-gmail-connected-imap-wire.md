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

The exact selected ConnectorSecrets record and same-store owner/slot
custody, protected explicit CA publisher equivalent to the legacy
OpenSSL SSL_CERT_FILE and SSL_CERT_DIR trust set, message decoding/
durable ingress receipt and actual worker activation remain separate
requirements. The TLS connector accepts only certificate-only selected
PEM bytes, no default/extra roots, and refuses nonpublic DNS endpoints;
the bytes alone do not prove approved path custody. Do not select or
activate this prototype without those producers.

Independent Python fixtures exercise the actual legacy poll worker and
stdlib IMAP parser using a synthetic byte stream only. Rust tests use
the same outgoing command and response fixture and synthetic certificate
only; no live provider, credential, trust path or mailbox is accessed.

```sh
cargo test --locked --manifest-path rust/userio-read-store/Cargo.toml --features gmail-native-imap
```
