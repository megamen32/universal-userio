# Telegram Rust connector: stored reads

Status: not deployed. The Rust HTTP executable implements only `channels.read`
against the existing UserIO SQLite store. It binds one configured UserIO owner
and Telegram account and checks both again inside the read-only snapshot; it
does not access Telegram credentials or sessions. Discovery and execution both
require the configured bearer-token file. The listener is loopback-only; use a
trusted TLS proxy if a remote caller is needed. Do not register this alongside
another connector advertising `channels.read` for the same account.

Native Rust queries open the existing SQLite database read-only, enable
`query_only`, and read under one snapshot. The store is not created or migrated.
Unlike the canonical method, this read does not expire old drafts or write any
read state. Schema and projection changes require parity tests against the
UserIO version deployed with this connector.

Start with trusted service configuration (never from caller input):

```sh
USERIO_CONNECTOR_DB=/path/to/userio.sqlite3 \
USERIO_CONNECTOR_USER=owner-id USERIO_CONNECTOR_ACCOUNT=account-ref \
USERIO_CONNECTOR_TOKEN_FILE=/run/secrets/userio-connector-token \
USERIO_CONNECTOR_ADDR=127.0.0.1:8080 ./target/debug/userio-telegram-grammers
```

Register that endpoint and token file with UserIO using the documented v1
connector configuration. The process does not log the token or message content.
The token file and all executable/configuration paths must be controlled by the
service administrator. The SQL projection must ship with the matching UserIO
schema: schema and behavior upgrades require compatibility testing.

Validation with a disposable store and synthetic data:

```sh
cargo test --locked
cargo build --locked
cargo build --locked --example native-fixture
PYTHONPATH=/path/to/userio/src TELEGRAM_FIXTURE_BINARY="$PWD/target/debug/userio-telegram-grammers" \
  /path/to/userio-python tests/stored_consumer.py
PYTHONPATH=/path/to/userio/src TELEGRAM_NATIVE_FIXTURE_BINARY="$PWD/target/debug/examples/native-fixture" \
  /path/to/userio-python tests/native_mcp.py
```

`Cargo.lock` is generated in Cargo's normal format. The pending CI change permits
verified generated lockfiles without exempting source files. No generated source
is included.

## Native lifecycle and remaining gaps

`native::OwnershipGuard::live(directory, account, key)` is the combined
cross-runtime admission, account and key guard. `PreparedClient::own_application`
requires this guard before constructing an in-memory `Client` and unstarted pool.
`start` transfers the guard into the runner task; graceful shutdown and dropping
the caller both request pool shutdown, with the guard retained until the runner
and its connections stop. The pool and client are not exposed. The matching JS
admission wiring is a separate integration. Construction performs no login,
session import or networking. `operations::{history,message,media}` use the
OpenTele2 `Invoker` boundary with grammers TL requests; isolated tests inject a
mock invoker. The real `Client` sender pool is not mocked or exercised end-to-end,
and these operations are not exposed by discovery. Grammers 0.11's public client
requires a `SenderPoolFatHandle`; its request type, channel and receiver are
private, and the sender opens `NetStream` directly. It has no injectable sender
or mock transport seam. The offline real-client test verifies only that a dropped
pool returns a dropped-request error. Typed successful responses have been tested
through the OpenTele2 invoker seam, not through the real client transport.
`PreparedClient::resume` opens an existing private, confirmed grammers SQLite
session, checks its self identity and home-key, and acquires combined ownership
before constructing its pool. The synthetic restart test verifies retained update
state. `start_verified` performs `updates.getState` and fetches the server's self
user before reporting success, requiring a matching non-deleted full identity;
all failures refuse readiness and shut down under the guard. Synthetic TL tests
exercise this check but not the real network or a complete authenticated runner.
The generic `lifecycle::Verified` ties remote identity and its first history call
to the matching ownership guard; synthetic responses exercise that same gate.
The current runner checks through this gate but discards the verified handle;
its first live operation and shutdown as one end-to-end path remain unproven.
`candidate::Candidate::create` is only a prerequisite: it acquires migration
admission and the account lock, creates a fresh private grammers SQLite file,
and removes its own unchanged file when dropped. `Candidate::bind` creates an
unstarted grammers client and pool using only that candidate session; neither
is exposed. A private, currently unwired lifecycle performs a non-authorizing
`help.getConfig` preflight, checks key ownership, signs in and verifies the
expected bot using that same client, then stops the runner before releasing
ownership. Cancellation also waits for runner shutdown in the owning task.
It cannot flush or promote a candidate.
For fresh candidates only, the candidate Session wrapper obtains an exclusive
per-key lock at `set_dc_option` before writing a newly established key. The
account and migration-admission locks precede pool creation. Grammers uses the
fresh key for `InitConnection` before this callback; `create_connection` returns
the callback error instead of dispatching the pending request if locking fails.
Offline tests exercise the shared ordering and synthetic shutdown, not the real
grammers transport or a Telegram login. The fake identity backend does not prove
the concrete client's network behavior. Production activation and cross-runtime
handoff remain disabled.
The crate-private entry point is `BoundCandidate::authenticate_bot`; it owns its
worker until runner shutdown even if its caller is dropped. It discards the
candidate on every outcome. A future durable promotion must instead retain the
verified candidate and its leases after `run_until_shutdown` completes, then
perform an independently designed SQLite durability and atomic replacement
protocol before releasing ownership; no such transition is implemented here.
Failure-safe candidate-session promotion is not implemented.
It does not create, convert or replace sessions or provide login. Session paths
and lock directories must be trusted and private. `start` remains only a passive
runner and exposes no operations; live operations are not wired.
Owner/bot authentication,
new-session provisioning, live history, poll ingestion, sending, reactions,
uploads, downloads, read receipts, production rollout and cutover are not
implemented. Synthetic TL fixtures are test-only. Do not retire GramJS.

An experimental `provider` module has scoped typed read, history, poll and
single-chunk document handlers. The production executable does not expose or
advertise them and continues to serve stored reads only. Its poll and message
read projection uses an injected canonical stored projection; it fails closed
when the message or its scope is absent. The poll is an additional field.
Tests inject an `Invoker` with serialized synthetic TL responses, not a mock
grammers sender; exact file bytes and mismatched peers are checked there. There
is a synthetic MCP-to-TL path through a test-only executable, not a production
runtime. A genuine user-initiated own-application login needs an explicit UI and
secret-safe handoff, own application credentials, user-controlled code or QR
and optional second factor, safe new-session provisioning, account binding and
the mixed-runtime ownership handoff before connection. None is implemented; no
session copying is supported. Documents over one MiB are refused before download; partial responses
are never reported as complete. No multi-chunk download is implemented.
