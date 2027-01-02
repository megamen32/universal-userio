# Native named Gmail SMTP STARTTLS source

This default-off candidate is for the existing named
`GmailMessengerProvider` / `HimalayaGmailOutbox` approved reply contract,
not the modern user-owned Gmail IMAP account (which is read-only). The
registered `himalaya:<alias>` and selected SMTP config alias, owner,
account, expected canonical sender and PLAIN authentication identity
must agree. The current supported endpoint is `smtp.gmail.com:587` with
mandatory STARTTLS; the legacy named registration writes this endpoint
and STARTTLS/PLAIN settings.

The existing bound action ID (`action_<64 lowercase hex>`), exact source
RFC Message-ID, recipient, reply subject and body produce the deterministic
`SHA256(alias + NUL + action_id)@userio.local` Message-ID and exact
decoded RFC822 plain-text reply. MIME encoding is transport-safe base64;
decoded subject/body/reference match the actual legacy named outbox
fixture. The wire opens plaintext only for greeting/EHLO/STARTTLS,
requires a clean upgrade boundary, verifies the same-stream TLS hostname
and explicit certificate-only roots via the existing pinned rustls ring
context, then EHLO/AUTH PLAIN/MAIL FROM/RCPT TO/DATA. There is no implicit
TLS trust fallback or plaintext authentication. The fixed host resolves
only through the existing conservative public-address guard.

Outcome is a provider submission observation only:

- Failure before any body write: not submitted, or definitive provider
  refusal.
- Explicit final DATA rejection: rejected, not accepted.
- Any write/read failure or malformed/ambiguous final reply after DATA
  begins: unknown. Never automatically replay this message.
- Exact final 250: SMTP accepted; subsequent QUIT failure or retained
  scope drift cannot erase actual acceptance. This does not confirm
  recipient delivery or a saved Sent copy.

The existing protected named SMTP config/password-helper publisher (the
current read-side TOML identity proves IMAP PLAIN only), exact admitted
source hash/durable draft claim, retained TLS policy equivalence, native
Sent append/search/readback and final transaction receipt are not bound
here. Do not select or activate this candidate without those producers.
It deliberately does not manufacture a `himalaya:` receipt or claim a
Sent copy exists.

Tests use exact synthetic named outbox MIME and the actual stdlib SMTP
protocol fixture with accepted, rejected and lost DATA responses, and a
fictional certificate only. No live provider/credential/CA path is used.

```sh
cargo test --locked --manifest-path rust/userio-read-store/Cargo.toml --features gmail-native-smtp
```
