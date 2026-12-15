# Telegram Rust connector: stored reads

Status: not deployed. The Rust HTTP executable implements only `channels.read`
against the existing UserIO SQLite store. It binds one configured UserIO owner
and Telegram account and checks both again inside the read-only snapshot; it
does not access Telegram credentials or sessions. Discovery and execution both
require the configured bearer-token file. The listener is loopback-only; use a
trusted TLS proxy if a remote caller is needed. Do not register this alongside
another connector advertising `channels.read` for the same account.

`read_store.py` is a small local Python bridge to the canonical UserIO store
projection. It opens SQLite in `mode=ro`, enables `query_only` and uses one read
transaction; it does not create or migrate the database. The canonical method
normally expires old drafts on read, so this bridge intentionally skips that
write and returns the current persisted snapshot instead. Python and the
installed UserIO package must be available. This bridge is not a second database
or a call back into the connector registry.

Start with trusted service configuration (never from caller input):

```sh
USERIO_CONNECTOR_DB=/path/to/userio.sqlite3 \
USERIO_CONNECTOR_USER=owner-id USERIO_CONNECTOR_ACCOUNT=account-ref \
USERIO_CONNECTOR_TOKEN_FILE=/run/secrets/userio-connector-token \
USERIO_CONNECTOR_PYTHON=/path/to/python \
USERIO_CONNECTOR_READ_HELPER=/path/to/connectors/telegram-grammers/read_store.py \
USERIO_CONNECTOR_ADDR=127.0.0.1:8080 ./target/debug/userio-telegram-grammers
```

Register that endpoint and token file with UserIO using the documented v1
connector configuration. The process does not log the token or message content.
The token file and all executable/configuration paths must be controlled by the
service administrator. The bridge uses internal store methods and must ship
with the same UserIO version: schema/API upgrades require compatibility testing.

Validation with a disposable store and synthetic data:

```sh
cargo test --locked
cargo build --locked
PYTHONPATH=/path/to/userio/src TELEGRAM_FIXTURE_BINARY="$PWD/target/debug/userio-telegram-grammers" \
  /path/to/userio-python tests/stored_consumer.py
```

`Cargo.lock` is compact TOML to satisfy the repository's new-file line limit;
after dependency changes regenerate it with Cargo, compact the package array,
and verify `cargo test --locked`. No generated source is included.

## Native lifecycle and remaining gaps

`native::PreparedClient::own_application(&ApiProfile)` constructs an in-memory
grammers `Client` and unstarted `SenderPool` using OpenTele2's own-application
connection parameters. It performs no login, session import, I/O or networking.
The caller owns the pool and must enforce one active client per account before
starting it; the library does not yet enforce that. Owner/bot authentication,
persisted provider sessions, live history, poll ingestion, sending, reactions,
uploads, downloads, read receipts, production rollout and cutover are not
implemented. Synthetic TL fixtures are test-only. Do not retire GramJS.
