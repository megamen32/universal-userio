# Rust migration: mail connector

2026-12-29. Mandatory existing REMOVE_AFTER deadlines cover concrete Python
mail implementations on the transition path. They do not disable current
mail ingress or remove SMTP/IMAP functionality. A deadline is the last
allowed day; the existing checker fails on any later day. This is a source
roadmap, not deployment approval.

| Remove by | Existing implementation | Replacement and proof required before removal |
| --- | --- | --- |
| 2027-01-31 | `gmail_reply_connector.GmailReplyConnector` | One registered account-bound draft connector, common approval generation and exact immutable original request ID, frozen peer/subject/reply anchor; tests reject wrong account, generation, peer, and unsupported operation before any SMTP submission. Preserve approved drafts and retained receipts. |
| 2027-02-14 | `messenger_email.GmailMessengerProvider` | Rust mail connector exposes the same registered reply and mirror projection; no direct dispatch fallback. Preserve tenant, provider account and exact source IDs, native Sent reconciliation hooks and evidence semantics; generic and draft callers pass the same contract tests. |
| 2027-02-28 | `channels.email.SmtpImapTransport` / `EmailChannel`; `adapters.HimalayaGmailOutbox`; `gmail_sent_reconciliation` | Rust SMTP/IMAP adapter supports exact stable RFC Message-ID for an explicit operation key, MIME header/body binding, bounded attachment reads, SMTP DATA outcome independent of QUIT, native Sent discovery and unique UID + read-only BODY.PEEK. Retain the Sent-copy append failure separately from SMTP acceptance. Provider acceptance is not recipient delivery; missing Sent does not prove non-submission. Test lost ACK with unique positive readback, duplicate/mismatched receipt rejection, no sending from reconciliation and no blind replays. Preserve mailbox/account credential bindings. |
| 2027-03-14 | `channels.gmail.HimalayaReader`, `gmail_ingress.UserIOIngressClient` + poller, `deploy/universal-userio-gmail-password` | Registered Rust ingress worker using bounded native mailbox access (or an explicitly retained supported Rust protocol component), same durable cursors, recent-message dedup, idempotent notification, per-account partial success/failure/inserted counts and unchanged capped retry/backoff. Keep the existing secret reference/capability boundary and never write raw provider errors, addresses, message contents or credentials into diagnostic logs. Switch unit/runtime wiring only after equivalent synthetic and authorized read-only evidence. |

The old `src` Python checker now also enforces the same marker in explicit
first-party runtime JS/TS/Go/shell and deploy Python sources. It deliberately
does not scan UI/web bundles, dependency trees, tests or generated code.
Existing mail logging and read-back tests remain in the integrated CI.
The checker is a deadline gate, not evidence that the replacement already
exists.

No change to live accounts, sends, provider credentials, cursors, storage,
or mail transport occurs in this planning commit. For SMTP providers lacking
native idempotence or authoritative submission history, a durable local
attempt ledger alone cannot make absence of Sent authoritative. Do not trade
a duplicate send or fabricated delivery confirmation for migration parity.
