# Telegram Rust fixture vertical

This is an **offline synthetic proof**, not a production connector. It does not
open Telegram sessions, perform login, read a real account, or send read receipts.
The synthetic endpoint is opt-in and accepts loopback connections only. Never
register it for a real account. No runtime migration or GramJS cutover is included.

The pinned OpenTele2 bridge maps a caller-owned application profile into grammers
connection parameters. The fixture exercises that mapping and grammers' actual
TL serialization and parsing for a message, poll and document; it does not use an official
application profile or import a session. Poll vote counts are aggregate only;
absent counts remain null and voter identities are not emitted. Login states
are synthetic values, not results from a live client.

The synthetic server advertises only `channels.read`, supports the v1 HTTP
envelope and requires a bearer token on both endpoints. Its chat is an empty
synthetic result and it does not expose a production data source. Other
operations, persistence, production credential handling, single-owner locking,
account continuity, owner/bot login, actual message ingestion and secure service
deployment remain unimplemented. Unsupported media is null; the fixture's
`poll` and `document` fields are not yet established public UserIO fields.
Do not treat the fixture as proof of live client behavior.

With Rust >= 1.89 and Cargo, run:

```sh
cargo build --locked
sh tests/blackbox.sh
PYTHONPATH=/path/to/userio/src TELEGRAM_FIXTURE_BINARY="$PWD/target/debug/userio-telegram-grammers" \
  python tests/consumer.py
```

The consumer test needs a UserIO checkout containing the v1 connector contract
and that checkout's Python dependencies. It starts and stops the synthetic
server itself; all data and credentials are temporary fixtures. The canonical
MCP consumer contract is `docs/connector-contract-v1.md` in the UserIO root.
