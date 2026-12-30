# Connector contract v1

This is an internal, language-neutral JSON/HTTP contract; it does not change the public UserIO API or MCP. A connector is trusted application configuration, never a URL supplied by an MCP client. Multiple connectors may be registered per `(user_id, account_ref)` for disjoint capabilities; the core selects exactly one advertising the requested operation. Overlap and indeterminate discovery fail closed. Accounts remain owned and authorized by UserIO. Discovery is not authorization and does not allow multiple clients to own one provider session.

## MCP facade target

The owner-approved [architecture](COMMUNICATIONS-ARCHITECTURE.md#one-reusable-mcp-facade-target)
requires one reusable MCP facade over this contract, configurable for one
provider or multiple providers. This section describes the intended facade,
not a second connector protocol or a claim that it is installed.

The facade reads `GET /v1/capabilities` and maps generic semantic MCP
operations to `POST /v1/execute` using the same capability and request/result
DTOs defined below. It forwards the authorized exact account and request
identity, propagates structured effect/receipt/readback evidence, and does
not implement native provider operations or invent alternative methods.
Providers may support different operation subsets. Unsupported is explicit,
not a reason to select another account or connector. Capability advertisement
does not authorize access: validate the principal, account, peer/chat and
operation permission before effectful dispatch, preserving approvals and
one-owner-per-session fencing. The same implementation is used by
single-provider and multi-provider configurations; no per-provider MCP
implementation, duplicated delivery journal or provider-name branch is
permitted in the gateway. Keep the currently published UserIO HTTP/MCP
schema stable until versioned replacement parity has been demonstrated.
A first standalone implementation (stdio MCP, discovery, reads, text send with
`reconcile` readback) is [rust/userio-mcp-facade](../rust/userio-mcp-facade/README.md);
it is not deployed.

## Interactive text and taps

Opt-in operation \`message.buttons\` uses one authenticated, explicitly permitted
account and chat binding. A grant for this operation permits sends, their status
reads and tap polls for that binding; it is not implied by text reply or history
permission. Current carrier: the
[verified Telegram connector](../connectors/telegram-grammers/README.md#inline-helper-for-interactive-messages-opt-in).

- \`input: {"mode":"send","chat_id":"…","text":"…","buttons":[{"id":"done","text":"Done"}]}\`
  uses the envelope's stable \`request_id\`. IDs are unique within the message
  and text/labels are plain text. A confirmed result has \`status:"sent"\`,
  the original \`request_id\`, \`chat_id\`, \`peer_ref\`, and \`message_ref\`.
  Reusing a committed request with different content is refused.
- \`input: {"mode":"status","chat_id":"…"}\` uses the original send's envelope
  \`request_id\` and never sends. The connector reads back the original message
  and exact keyboard when a transport receipt is incomplete. A missing history
  match after submission is not evidence that the message was never sent.
- \`input: {"mode":"poll","chat_id":"…","cursor":0}\` reads a bounded page of
  durable tap events and returns \`next_cursor\`. Events carry \`event_id\`,
  the original send \`request_id\`, \`message_ref\`, \`button_id\` and \`actor_ref\`.
  The chat identifies the **originating send**, not independent proof of where
  the Telegram client tapped. A tap is stored once per provider query identity.
  Retrying the same cursor may replay the same event ID: consumers should
  commit their processing and cursor atomically or deduplicate by event ID.
  Continue polling when \`provider_pending\` is true even if this page is empty;
  null means provider progress was unavailable but stored events were returned.

## Discovery

Both endpoints require `Authorization: Bearer <token>` from trusted configuration. The token must never appear in JSON, the endpoint URL, logs or MCP input. Redirects are rejected. `GET /v1/capabilities` returns JSON:

```json
{"version":1,"capabilities":["channels.read"]}
```

The verified Telegram Rust connector internally observes provider state and its
own identity, independently of advertised operation support. When the HTTP
admission handler is idle, a native probe has a three-second total deadline.
A healthy response resets the failure streak; one timeout or a busy actor
does not trigger retirement. Three consecutive failures spanning at least
120 seconds (with bounded growing probe pauses), confirmed identity mismatch,
or actual actor completion cause a nonzero whole-process exit after the
current handler has settled. The account/key ownership fence remains pinned
until process death. The connector never starts another owner or resubmits
a mutation with an unknown receipt. The deployment supervisor must restart
a failed process only after its exit. Watchdog retirement and an explicitly
failed verified-provider connection attempt close any listening socket and wait
only for the remainder of a minimum 120-second process lifetime, with the
ownership fence pinned. Pre-connection local configuration, session, ownership
and listen-port refusals retain their immediate error semantics. This keeps self-failure starts below the existing five-starts in
300 seconds storm guard without serving stale capabilities. After an explicit
verification error the prebound listener is closed before a bounded three-second
native cleanup; remaining runtime retirement retains the account/key fence.
This is not a retry inside the failed process and does not bound or repeat
startup verification itself.
An explicit SIGTERM/INT interrupts the lifetime delay; external kills/restarts
are outside this self-failure pacing guarantee. Normal SIGTERM remains unchanged.
No external retry of unknown actions is authorized by this health behavior.

## Execute

`POST /v1/execute` takes JSON. A read has exactly one target, either `chat_id` or `message_id`; IDs are scoped to the locally authorized account. No credentials or private stored message bodies are included in the request.

```json
{"version":1,"request_id":"a-unique-request","operation":"channels.read","account_ref":"account","input":{"chat_id":"conversation"}}
```

The connector echoes `request_id`. Results use the existing UserIO read shapes:

```json
{"version":1,"request_id":"a-unique-request","ok":true,"result":{"chat":{"id":"conversation","messages":[]}}}
```

For `message_id`, the result contains `message` instead of `chat`. Errors have this shape:

```json
{"version":1,"request_id":"a-unique-request","ok":false,"error":{"code":"not_found"}}
```

Error codes: `unsupported_operation`, `invalid_request`, `forbidden`, `not_found`, `unavailable`, `unknown`. A timeout or invalid execute response is `unknown`: do not automatically retry with another connector. A discovery failure is `unavailable`. The implementation limits responses and sets network timeouts.

## Existing Messenger operations

Capability names are the existing `OPERATIONS` in `src/universal_userio/messenger.py` (for example `react`, `reply`, `file`, `file_upload`, `download`), not a new catalog. Discovery indicates support only; Messenger still applies account, token, route, source binding, explicit approval and durable receipt policy. File upload is staged locally and its approved bytes are included only in the selected `file` request. The `input` for a Messenger mutation is its existing immutable Messenger action envelope; staged files add `upload_data_base64`. `download` receives `{"message":<existing projected message>,"attachment_index":0}`. Mutation success requires `"effect":"accepted"` alongside `ok:true`; an explicit pre-submission refusal is `ok:false` with `error.code` of `invalid_request`, `forbidden`, `unsupported_operation` or `not_found` and `error.effect` of `none`. Any other or malformed error, missing effect, timeout or wrong request identity is unknown; preserve the durable claim and do not try another connector. `download` success also carries `effect:accepted`.

An approved draft uses the existing `reply` capability, separately from Messenger approval. Its wire input is `{"kind":"draft","conversation_id":"...","peer_ref":"...","text":"...","reply_to":null,"attachments":[]}`; a non-null `reply_to` is `{ "message_ref":"...", "expected_text":"...", "thread_ref":null }`. Each approved attachment is `{ "filename":"...", "mime_type":"...", "size":1, "sha256":"...", "data_base64":"..." }`. An optional `entities` list carries styles over the exact `text`: `{ "type":"bold|italic|link|quote", "offset":0, "length":1, "url":"https://..." }`, with offsets in UTF-16 units; it is present only when `messages.prepare` received valid spans. A connector advertises the `formatting` capability (account flag `formatting`) when it can show them; any other connector ignores the field and sends the same plain text, and a span that does not fit drops all of them. Formatting never fails a send. Destination and anchor come only from the existing owner-scoped binding; absence or mismatch is an error before submission. A successful draft result is `{ "status":"sent", "peer_ref":"...", "message_ref":"..." }`, with matching destination and nonempty provider message reference; unlike Messenger results this draft shape does not require a top-level effect. All submission occurs behind the original durable approval claim.

## Registration

### Passive Telegram event extension

The separately registered account inbound bearer may POST to `/v1/messages` with
`{"route_id":"telegram","account_id":"telegram:123","event":{...}}`.
The existing `message` envelope stays incoming-only. Event `cursor` is a decimal
string. HTTP 202 echoes `account_id` and `cursor` after storage; require both
before acknowledging the upstream cursor. Replays are expected.

* `new_message`: `message` includes numeric `peer_id`, positive `id`, ISO 8601
  `date`, text `message` and boolean `outgoing`. Identity is account + peer + id.
  For outgoing messages `origin` is `connector` on a matching send receipt or
  `unattributed` otherwise. Neither means a human took over. Store as outgoing,
  never as an incoming trigger. A history repair can share the gap cursor.
* `message_read`: `inbox:false`, numeric `peer_id`, `max_id`. The monotonic
  outbox watermark also applies to messages inserted later.
* `gap_detected`: both retention and stream gaps leave an incomplete marker
  in `telegram_passive_events`. The response adds `peers` mapping each known
  peer to its latest stored native message id for history repair. Gaps are
  account-wide; successful repair of known chats cannot prove completeness.

For approved drafts `request_id` is `<draft id>:<generation>`. The session-host
connector uses the draft id as operation key across generations.

### The account's own profile

`own_profile` (read, no peer) answers `{"profile":{"display_name","about","username","photo_ref","limits":{"display_name","about"}}}`:
what people see on the account and how long its texts may be in this network.
`set_profile` (write) takes `request_id` and any of `display_name`, `about`,
`photo` `{"data_base64","sha256"}` (JPEG) and `remove_photo_ref`, checks all of
them before the first provider call and answers the profile read back plus the
`photo_ref` it uploaded. A repeated `request_id` finishes the missing parts and
never adds a photo to the profile twice. Advertise both or, for a read-only account, only
`own_profile`.

`own_showcase` (read, no peer) answers `{"showcase":{"birthday","stories","music"}}`: `birthday` is
`{"day","month","year"}` or null, a story has `story_ref`, `date`, `expires`, `kept` and `caption`, a
track has `music_ref`, `title`, `performer` and `seconds`. `set_showcase` (write) takes `request_id`
and exactly one of `birthday`, `story` (`data_base64`, `sha256`, `mime_type`, `caption`, `keep`),
`music` (`data_base64`, `sha256`, `mime_type`, `title`, `performer`, `seconds`), `remove_birthday`,
`remove_story_ref` and `remove_music_ref`. It answers the `ref` of what was added and the showcase
read back; `showcase` is null when the change is made but could not be read. A repeated `request_id`
never publishes twice. An account link never offers `set_showcase`.

### Restrictions of an account

`account_events` may carry `restrictions` beside `events`: the newest 20 refusals
that concern the whole account, oldest first. They are repeated on every read and
do not move the cursor; a connector that cannot tell omits the field.

```json
{"at":1798500000,"reason":"wait","wait_seconds":86400,"code":"FLOOD_WAIT"}
```

* `first_contact_blocked`: the provider refuses messages to strangers;
* `wait`: a sent message was refused for `wait_seconds`; waits of reads are left out;
* `session_ended`, `session_conflict`: the login no longer works;
* `account_banned`: the provider closed the account.

`at` is in Unix seconds, `code` is the provider's own name, for diagnostics only.
The same reason within an hour is one restriction. Ignore reasons you do not know.

### Accounts without a connector

`userio.messenger.account_read` answers `flags`, `account_events`, `history_page`,
`reconcile`, `conversation` and `profile` for a Telegram account that has no
registered connector from UserIO's own store (`stored_account.py`), with the same
result shapes. The feed starts with the first read and keeps 14 days; a consumer
that stayed away longer, or came back with a foreign cursor, gets `gap`. Imports
of messages older than a day are not events. `reconcile` answers `absent` only
when the original draft was never submitted. Searching, joining, forwarding and
deleting need a connector and are reported as unsupported.

The trusted server environment variable `USERIO_CONNECTORS_V1` is a JSON array, for example:

```json
[{"user_id":"owner","account_ref":"account","url":"http://127.0.0.1:8080","token_file":"/run/secrets/connector-token"}]
```
For stored Matrix or WhatsApp reads without an additional process, the same trusted configuration may instead contain an explicit in-process registration:
```json
[{"user_id":"owner","account_ref":"matrix:account","adapter":"matrix"}]
```
The built-in adapter names are the factory keys in `src/universal_userio/connector_bindings.py`. Each entry must have exactly one binding type: `adapter`, or both `url` and `token_file`. Unknown names and mixed forms stop startup. Explicit account registrations take precedence over local defaults. An HTTP connector for an existing owned account and conversation needs no provider factory in core.

The web client reads `web_upload_mode` from account capabilities. `messenger` requires both `file_upload` and `file` and binds the upload to the original source message through approval. `disabled` hides the picker; `null` preserves the existing draft upload controls. For registered Messenger actions, opaque message IDs are bounded to 256 non-whitespace characters; provider-specific ID checks still apply on Telegram, VK, MAX, Dion and Gmail.

`media_send` and `schedule` use the draft envelope with ordered UserIO upload IDs for staged media. These operations require access to the account-bound upload store. `schedule` adds `schedule_date` (Unix seconds) and expects `status: scheduled`. A connector without shared storage advertises `media_inline` next to `media_send`: its attachments then have the inline shape of `reply` above and `entities` carries the styles of the caption; more than 16 MiB of files together is refused before submission. A connector without shared storage can use the Messenger file envelope with inline bytes. A missing or ambiguous draft operation fails before submission and releases the claim. An uncertain result after dispatch keeps the claim.
Only the explicit `matrix-reply` binding advertises draft `reply` in addition to `channels.read`; existing `matrix` registrations remain read-only. Account send permission, user scope and approval still apply. Do not register both for the same account: overlapping reads fail closed. The binding uses the existing plain-text sender and rejects reply anchors, threads and attachments before submission rather than dropping them; encrypted rooms are also rejected by the sender. It does not expose edit, reactions, media or other Matrix provider capabilities. Encryption checks, account identity and Matrix transaction receipts remain those of the existing sender; an indeterminate outcome stays claimed for the existing read-only reconciliation path. Synthetic provider evidence covers matching transaction, sender, room and content, ambiguous matches and wrong scope; provider history that lacks a transaction ID cannot confirm delivery. No new Matrix provider session is created.

This is operator-controlled service configuration, not user input. The token file is administrator-owned and read on each request. Each registration has its own token. Register only trusted endpoints, and use TLS where the network is not trusted. Unregistered accounts retain their existing local read path without network traffic. Registered reads require an existing locally owned conversation, enabled account read permission, UserIO read capability and applicable token/chat grant before discovery or dispatch. A configured connector must advertise the operation; conflicting eligible registrations, unauthorized targets and unsupported operations fail closed. For an in-process test or application registration, construct `HttpConnector(url, token=token)` or `HttpConnector(url, token_file=path)` and register it with `ConnectorRegistry({(user_id, account_ref): [connector]})`.

For a trusted binding needing the existing Dion HTTP media limits, add `"http_download_max_bytes":20971520,"http_download_max_index":7` to that binding's local configuration. The defaults are 2097152 bytes and index 99; allowed byte limits are positive integers up to 20971520 and index limits are integers from 0 to 99. These are local HTTP policy, not remote discovery or request fields. They do not widen MCP limits. A configured limit does not establish provider support or account permission.

The `channels.read` wire operation supports one exact target, not cursor pagination. `before_id` on a configured connector is rejected; `history_limit` is applied by the core to the returned messages. Stored Messenger history retains its existing offline pagination semantics.

## Explicit human read acknowledgement

The existing human conversation read action has a distinct native connector
operation `read.ack`, never an implicit effect of `channels.read` or
`history.refresh`. Only the authorized human read path (including its
existing automatic/stealth preference) dispatches this operation. Request
input is `{"conversation_id":"...","peer_ref":"...","message_id":"...","max_id":77}`
with the exact locally owned non-outgoing cursor and positive native ID.
The registered verified owner must have account read permission; send/reply
permission is not required. No generic public Messenger mutation tool or
new account grant is created.

On Telegram native owner, the connector uses messages.GetPeerDialogs to
observe this exact dialog's inbox read watermark and messages.ReadHistory
(or channels.ReadHistory for channels). It sends at most once per request
when the observed watermark is below the requested cursor, then reads the
same watermark again even if the RPC reply is lost. Only a watermark at
least the requested ID confirms this monotonic effect. An already reached
watermark requires no new mutation. A missing/mismatched/insufficient
readback is not success; no blind retry. The accepted v1 result is
`{"account_ref":"...","peer_ref":"...","max_id":77,"read_inbox_max_id":77,"provider_read_acknowledged":true}`
with outer `effect:accepted`. Core validates identity and watermark before
updating local read state. Registered accounts do not fall back to another
owner; unregistered legacy QR accounts retain their old read receipt path
until native cutover. Passive reads never call this operation.

## Stored Messenger history

The canonical Messenger capability `history` is a read-only v1 operation. Its input is `{"conversation_id":"...","limit":50,"cursor":""}`; `limit` is 1–100 and `cursor` is an opaque, account-and-conversation-bound continuation. The successful `result` is the existing `userio.messenger.v1` stored-history response: `schema`, `account_ref`, `conversation_id`, `messages`, `next_cursor`, `partial`, `fresh:false`, `mode:"stored"` and `more_stored`. Messages retain their existing projection and ordering. This operation never acknowledges or marks provider messages as read and does not request a provider refresh. Unregistered accounts, registrations that advertise no history, and a single unreachable registration retain local offline history. Multiple handlers with indeterminate discovery, overlapping handlers, and any denial or failure after history dispatch fail closed without fallback. User, account and room authorization precede discovery. Cursor validity and source account binding are enforced by the selected connector.

## Live Messenger history

`history.refresh` is a distinct optional capability; advertising `history` alone never implies live access. Its input is `{"conversation_id":"...","limit":50,"cursor":""}`. The connector resolves the conversation and peer from its own account-bound store, validates the cursor against that account, conversation and peer, and returns `{"messages":[...],"next_cursor":"...","partial":true,"more_stored":false,"page_limit":50}`. Messages use the existing Messenger source/author/text/time/media projection. The core validates the entire bounded page and every identity against its own authorized conversation, then imports it in one passive transaction before returning `fresh:true`, `mode:"provider"`; it never marks provider messages read or triggers incoming-message automation. Missing capability, ambiguous discovery, authorization failures and malformed pages fail closed; a refresh never falls back to cached data as fresh. Stored reads retain their existing behavior and cursor format.

An explicit `dion-history` local registration exposes only the first page via the existing account-bound Dion client and its current `after=""` request. It rejects non-empty cursors and returns `partial:true` with no continuation, including for full or empty pages: native pagination boundaries and completeness remain unverified. It adds no send permission and does not change unregistered accounts or stored history.

An explicit `vk-history` local registration exposes the existing personal-account VK refresh adapter; the account must be enabled, readable and bound to a personal connector credential. The existing opaque offset cursor remains bound to the account, peer and conversation, and pages remain capped at 99. This registration does not add mutation rights or change stored reads or unregistered behavior.

Supported local MAX, personal VK and connector-backed Dion accounts use `history.refresh` and atomic passive page import. Dion returns a partial first page and rejects nonempty cursors. Explicit registrations always win; missing or denied capabilities never fall through to local clients.

An already injected, account-bound `RelayMessengerProvider` also uses the local `history.refresh` binding when no explicit registration exists. Its adapter retains `omitted_count`, `partial` and the opaque continuation; omitted authors never become guessed projections. The optional nonnegative bounded `omitted_count` is accepted only for this trusted in-process binding, not arbitrary HTTP connector pages. Routing metadata is retained and the whole page, including attachments, commits atomically. This does not create a runtime Relay registration.

The existing local mirror reader also uses a trusted local `history.refresh` binding when its account has no explicit registration. Its pre-existing `/reconcile` transport remains unchanged; the binding validates the existing stored projections and preserves its scan evidence, completeness, exhaustion, coverage and cursor without importing the rows again. Extra scan fields are accepted only from this trusted local binding, not ordinary connector pages. No cached page is labeled fresh without the mirror's existing transport receipt.

Other trusted injected local providers retain their existing `history` and `import_projection` behavior together in an account-scoped registry adapter. Explicit registrations always take precedence, including refusals and invalid results; no v1 failure invokes the legacy importer. Legacy provider callbacks retain their original error and import semantics and do not acquire the v1 importer's atomicity guarantee.

## WhatsApp reply registration

The explicit `whatsapp-reply` local registration exposes approved plain-text draft replies through the existing account-scoped WhatsApp bridge. The existing `whatsapp` registration remains read-only. Attachments and anchored replies are refused; uncertain sends are not replayed and require exact original-attempt readback.
