# Telegram through the session host

One process per trusted UserIO account binding. No Telegram session, Python SDK,
handshake, or provider connection. Register the loopback listener (`PORT`) with
`CONNECTOR_TOKEN_FILE` for discovery and execute. Set `ACCOUNT_REF` to the UserIO
account and `HOST_ACCOUNT` to the corresponding broker account id. Configure
`HOST_URL` (origin), `HOST_TOKEN_FILE` (operation:execute), `USERIO_URL` (origin)
and a distinct `INBOUND_TOKEN_FILE` registered in `USERIO_INBOUND_CONNECTORS`.
Use private files and a persistent, account-specific SQLite path `CLAIMS` for
draft keys, intent digests and sent ids. Keep the same consumer and executor.
Never run a second reader on this binding. See the [v1 contract](../../docs/connector-contract-v1.md).

Only approved text draft `reply` is advertised with `rpc` and `send_message`.
Numeric reply anchors require `get_messages` and an exact text match. Unsupported:
attachments, threaded sends, group search and public unbounded history reads.
The passive stream requires `events` and `events.subscribe`. The host owns the
cursor. Pending sends are reconciled by key only; unresolved outgoing events
remain unattributed. A missing receipt never authorizes another send.

The older host lacks group search and history without explicit ids. The newer
Rust HTTP contract documents native `get_messages` pages (`limit`, `offset_id`);
only gap repair uses these pages for known peers. No Telegram fallback. A gap
cannot establish history for unknown chats. No media download is attempted.

Offline CI: build with `cargo build`, then run `python -m pytest -q test_offline.py`
with UserIO installed. Only synthetic loopback servers and temporary stores are used.
