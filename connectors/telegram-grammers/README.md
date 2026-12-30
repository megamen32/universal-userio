# Telegram Rust connector: stored reads

Status: not deployed. By default the Rust HTTP executable implements only
`channels.read` against the existing UserIO SQLite store and does not access
Telegram credentials or sessions. An explicit trusted-host opt-in can bind a
verified Rust owner for single-message channel reads, as described below.
It binds one configured UserIO owner and Telegram account and checks both again
inside the read-only snapshot. Discovery and execution both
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

### Optional verified owner (not enabled by default)
Only a trusted service administrator may add the following to the service's
private configuration; never supply these values through MCP:

```sh
USERIO_CONNECTOR_VERIFIED_OWNER=1
USERIO_CONNECTOR_SESSION_DIR=/private/userio-rust-sessions
USERIO_CONNECTOR_API_ID=<own-application-id>
USERIO_CONNECTOR_API_HASH_FILE=/private/own-application-hash
```

The private directory must contain the connector's own previously confirmed
Rust session. The executable
derives the confirmed filename from the configured account; it does not accept
a caller-supplied session path or import/copy GramJS sessions. The directory
and hash file must be private. Missing or invalid configuration, absent or
unsafe session, identity mismatch or ownership contention refuses startup.
Once admitted, startup connects to verify the remote account before serving;
termination waits for the owned runner to shut down. User-authorized enrollment
and production activation are not yet wired or validated; do not opt in until
those are explicitly provided and authorized.

### Inbound (passive reception)

`USERIO_CONNECTOR_INBOUND_BINDING` turns the verified owner into the account's
single update reader. Two forms are accepted:

```json
{"account_ref":"telegram:<id>","port":"18093","token_file":"/private/inbound-token"}
{"account_ref":"telegram:<id>","peer_id":"<peer>","conversation_id":"<room>","port":"18093","token_file":"/private/inbound-token"}
```

The account form receives incoming messages and service events through the
standard grammers `UpdatesReceiver` (baseline state on a fresh session, gap
catch-up, arbitrary batches) and posts each one to the core `POST /v1/messages`;
the core names the conversation from the account-scoped inbound credential
(`USERIO_INBOUND_CONNECTORS`) and creates a conversation for a new peer. The room form is the
single-conversation fixture binding. Update state is saved only after the whole
batch reached the core, so a restart re-fetches an undelivered batch. Photos and
documents retain attachment metadata; the connector can download supported
photos and documents up to 20 MiB. Other media are retained as generic attachments.
Peer names come from Telegram updates or the existing conversation when available.

Validation with a disposable store and synthetic data:

```sh
cargo test --locked
cargo build --locked
cargo build --locked --example native-fixture
cargo build --locked --example verified-fixture
cargo build --locked --example ownership-fixture
PYTHONPATH=/path/to/userio/src TELEGRAM_FIXTURE_BINARY="$PWD/target/debug/userio-telegram-grammers" \
  TELEGRAM_OWNERSHIP_FIXTURE_BINARY="$PWD/target/debug/examples/ownership-fixture" \
  /path/to/userio-python tests/stored_consumer.py
PYTHONPATH=/path/to/userio/src TELEGRAM_NATIVE_FIXTURE_BINARY="$PWD/target/debug/examples/native-fixture" \
  /path/to/userio-python tests/native_mcp.py
PYTHONPATH=/path/to/userio/src TELEGRAM_VERIFIED_FIXTURE_BINARY="$PWD/target/debug/examples/verified-fixture" \
  /path/to/userio-python tests/verified_mcp.py
```

`Cargo.lock` is generated in Cargo's normal format. CI permits generated
Cargo-format lockfiles without exempting source files. No generated source
is included.

## Native lifecycle and remaining gaps

The offline passive update path records an account-scoped incomplete marker in
the guarded owner's local directory before readiness. Missing state is
uninitialized, not proof of freshness; ordinary later updates do not clear the
marker. No verified gap recovery is implemented, and the native passive sink
remains disabled. The loopback fixture is synthetic and does not prove live sync.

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
The guarded lifecycle verifies remote identity before serving requests, and its
stored-channel message and bounded history reads resolve peer authority from the same session used
by the client. The ordinary authenticated v1 server can receive a verified
owner explicitly at composition and overlays the exact scoped stored message
with the provider's message and aggregate poll. History requests at most 50
messages and only returns messages that already have an exact stored projection;
missing projections fail closed. The default executable supplies
no owner and remains offline stored-read only. The external fixture exercises
the public MCP and ordinary HTTP handler using a synthetic invoker and disposable
store; it does not prove real Telegram transport.
The separate ownership fixture creates a disposable confirmed-shaped SQLite
session and a real grammers client/pool without invoking the provider. It holds
the real guard while the ordinary executable refuses the competing opt-in,
then shuts down and reacquires ownership. This does not verify remote identity.
The existing dropped-pool test exercises the concrete client up to an
unavailable invocation; synthetic responses start at the separate Invoker seam.
`candidate::Candidate::create` is only a prerequisite: it acquires migration
admission and the account lock, creates a fresh private grammers SQLite file,
and removes its own unchanged file when dropped. `Candidate::bind` creates an
unstarted grammers client and pool using only that candidate session; neither
is exposed. A private, currently unwired lifecycle performs a non-authorizing
`help.getConfig` preflight, checks key ownership, signs in and verifies the
expected bot using that same client, then stops the runner before releasing
ownership. Cancellation also waits for runner shutdown in the owning task.
For fresh candidates only, the candidate Session wrapper obtains an exclusive
per-key lock at `set_dc_option` before writing a newly established key. The
account and migration-admission locks precede pool creation. Grammers uses the
fresh key for `InitConnection` before this callback; `create_connection` returns
the callback error instead of dispatching the pending request if locking fails.
Offline tests exercise the shared ordering and synthetic shutdown, not the real
grammers transport or a Telegram login. The fake identity backend does not prove
the concrete client's network behavior. Production activation and cross-runtime
handoff remain disabled.
The in-memory account-bound challenge and guarded candidate handoff are unwired:
they do not implement a user-facing challenge response or authenticate a user.
The private identity verifier uses the candidate's own client; the private commit
reuses guarded publication after runner shutdown. Offline tests separately exercise
synthetic Invoker replies and disposable publication; they do not prove an
end-to-end login or successful real transport. The next missing transition is a
user-authorized challenge exchange tied to that same candidate and client. The
challenge transition is ordinary in-memory code, not a live authentication
mechanism; synthetic transport replies are test-only. Draft and reaction writes
are exposed only by explicitly opted-in synthetic fixtures, not the concrete
client. Keep
GramJS unchanged until full account-specific handoff and rollback are proven.
The crate-private entry point is `BoundCandidate::authenticate_bot`; it owns its
worker until runner shutdown even if its caller is dropped. After same-client
verification and writer shutdown it publishes a candidate while retaining account
and key ownership. Renewal requires an unchanged account-bound confirmed session.
Offline disposable SQLite tests cover restart, renewal, contention, cancellation,
stale state and sidecars; a post-publication sync failure reports uncertain
durability. This private flow is not wired into the executable or verified against
Telegram. Session paths and lock directories must be trusted and private.
`start` does not verify identity; only `start_verified` can start a confirmed
session for guarded provider requests. The default executable attaches no owner;
the trusted-host opt-in above attaches only a verified client. Production login and session
provisioning, live history, broad poll ingestion, sending, reactions, uploads,
downloads, read receipts, rollout and cutover remain unwired. Synthetic TL
fixtures are test-only. Do not retire GramJS.

An experimental `provider` module has scoped typed read, history, poll and
single-chunk document handlers. The production executable does not expose or
advertise them and continues to serve stored reads only unless a trusted host
composes a verified owner. Its single-message poll read overlays the canonical
stored projection and fails closed when the message or its scope is absent.
The poll is an additional field.
Tests inject an `Invoker` with serialized synthetic TL responses, not a mock
grammers sender; exact file bytes and mismatched peers are checked there. There
is a synthetic MCP-to-TL path through the ordinary handler, not a production
runtime. A genuine user-initiated own-application login needs an explicit UI and
secret-safe handoff, own application credentials, user-controlled code or QR
and optional second factor, safe new-session provisioning, account binding and
the mixed-runtime ownership handoff before connection. None is implemented; no
session copying is supported. Documents over one MiB are refused before download; partial responses
are never reported as complete. No multi-chunk download is implemented.
# Passive incoming update seam

`incoming::owner_update` projects a verified owner's grammers `NewMessage` to
the raw update accepted by the bounded, synchronous `incoming::consume` path.
The caller supplies the already trusted account, stored peer, loopback ingress
port and dedicated inbound-only secret-file binding. No second client or queue
is created. The existing owner in `native.rs` still holds but does not consume
its update stream; live activation and update checkpoint/recovery are not wired.
Only text messages without media are currently projected. Stop is checked
before reading and before submitting each message; an in-flight request cannot
be cancelled by that check, and an uncertain HTTP result is not retried.

# Forum topics

`forum_topics.list` and `forum_topics.create` work on one stored supergroup
conversation of the verified owner. Each call first reads the channel with
`channels.getChannels`: it must be a joined forum supergroup, and creation
also needs creator or `manage_topics` admin rights. Refusals return
`effect: none` with a stable `reason` such as `forum_manage_topics_required`.
Listing is bounded to 100 topics per page and returns `next_offset` until an
empty page; a short page is not the end. Creation claims the shared durable
admin journal before one `messages.createForumTopic` with a request-derived
`random_id`, and reports `complete` only after `messages.getForumTopicsByID`
reads the same title back. A lost reply stays `unknown` and is never sent
again. Editing, closing, deleting and pinning topics are not implemented.
`tests/forum_topics_mcp.py` drives the public MCP tools against the synthetic
transport in `tests/forum_topics_transport`; it proves no real Telegram path.

### Inline helper for interactive messages (opt-in)

The \`message.buttons\` operation uses the **already running verified account
actor**. Do not start another connector or copy the account's session. The
existing [reusable MCP facade](../../rust/userio-mcp-facade/README.md) exposes one
\`message_buttons\` tool. The connector does not advertise the operation unless
the exact account already has reply permission and these settings are present:

| Connector setting | Value |
| --- | --- |
| \`USERIO_TELEGRAM_INLINE_ACCOUNT_REF\` | Exact registered account reference |
| \`USERIO_TELEGRAM_INLINE_CHAT_ID\` | Exact stored UserIO conversation ID |
| \`USERIO_TELEGRAM_INLINE_PEER_ID\` | Exact native peer ID for that conversation |
| \`USERIO_TELEGRAM_INLINE_TOKEN_FILE\` | Private runtime projection of the helper token from GPT Admin secrets, not the token itself |

Use one dedicated BotFather bot with [inline mode](https://core.telegram.org/bots/inline)
enabled, no webhook, and no competing Bot API polling consumer. The connector
uses the existing private, persistent reply journal directory; retain
\`inline-buttons.sqlite\` across restarts. The helper answers only the expected
actor's matching inline query; text is published by the account with visible
bot attribution, not by the helper. Initial binding is to one chat (Saved
Messages, a private DM, or a basic group; not a broadcast or supergroup).

For ExManager acceptance, first verify the live account binding and exclusive
session owner, the helper binding above, and that the configured test chat
contains no other people. In the facade grant \`message.buttons\` for that
account only and allow at least 45 seconds for the provider call. Discover
\`message_buttons\` with \`tools/list\`. Send a reminder with two buttons and one
stable request ID. Look for the account sender, visible “via @bot” and both
buttons in the chat and confirm the same \`message_ref\` using \`mode: "status"\`.
Tap once. Poll with the prior cursor (initially 0), persist the event ID and
advance using \`next_cursor\`. Check the returned send ID, selected button ID
and message reference; polling after the consumed cursor must not return that
tap again. Do not use a real recipient, bot token in a message, or a second
account session for acceptance.

Telegram references: [getInlineBotResults](https://core.telegram.org/method/messages.getInlineBotResults),
[sendInlineBotResult](https://core.telegram.org/method/messages.sendInlineBotResult),
[answerInlineQuery](https://core.telegram.org/bots/api#answerinlinequery),
[CallbackQuery](https://core.telegram.org/bots/api#callbackquery).
