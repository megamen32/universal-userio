# Rust migration: files, drafts, media, HTTP/MCP and web boundary

Baseline: `c2221b128b093c4dd65c0425f4debcf0266a5b6c` (2026-12-29).
This is the API/files lane of the mandatory migration, not authorization to
deploy or perform provider writes. The dates below are removal deadlines,
not estimates or instructions to delete a healthy implementation before its
replacement passes. The existing check fails on the day after the marker.
Core dispatcher, service, account/store migration, provider mutations and
calls are coordinated separately; this lane does not introduce a second
registry, journal, account authority, or protocol.

## Common contract and dependency order

1. Use the current language-neutral connector request/result envelope documented
   in `docs/connector-contract-v1.md`, the account registry and immutable
   identity/projection in `src/userio_adapter_sdk/{__init__,omnichannel}.py`
   as the behavioral source. Extend the shared Rust contract once, with
   fixtures consumable by the existing Python runtime and Rust connectors.
   Do not invent a separate attachment protocol. Existing Rust Telegram
   crates `connectors/telegram-grammers` and `connectors/telegram-session-host`
   are examples of connector/host separation, not blanket replacements for
   accounts on other providers.
2. The Rust common interface must carry exact account and peer/conversation,
   source message and thread, native message/attachment ID and ordinal,
   operation, request ID and approved payload hash. Distinguish attachment
   metadata (stored/declared metadata, no download side effect), bounded
   download, local staging, binding, provider upload/send, and authoritative
   counter-read of each effect. Derive user and grants from the authenticated
   principal, never trust a caller-supplied user ID, route or provider URL.
3. Introduce typed operations incrementally, then register all native routes
   at account enrollment/startup, then remove provider-name fallbacks. Run
   both implementations against **the same synthetic fixture stream**, not
   two live provider writes. Ownership and grants must match before any I/O;
   missing/unavailable registered capabilities must not fall through to an
   alternate provider or older credential.
4. Core storage owns the one durable SQLite writer/migration. Rust file and
   draft commands either use the same canonical storage port/seam or follow
   its transactional cutover. Never independently create a second production
   upload/draft journal. The old reader is the rollback tool until verified
   schema compatibility is established. Rust HTTP/MCP edge depends on those
   core interfaces and file workers; browser clients stay TypeScript.

## 2027-01-24: retire actual provider-name attachment/upload bypasses

| Current source (baseline line) | Deadline marker | Required replacement |
|---|---|---|
| `http_api.py:1719` POST conversation uploads source-keyed fallback | Jan 24 | Resolve exact owned account and declared staging+file capability. Preserve body limits and native raw upload vs JSON payload without arbitrary URLs or filesystem paths. |
| `http_api.py:2680` GET conversation upload status legacy MAX/VK binding | Jan 24 | Current conversation-bound legacy upload IDs remain readable through versioned durable binding, not the provider-name factory. New source-bound staging uses the canonical request/scope/hash identity. |
| `http_api.py:2918` GET attachment raw local/direct fallback; `:3014` registered metadata fallback; `:3031` unregistered metadata fallback; `:3173` adapter selection helper | Jan 24 | Registered metadata/download operations (including connector absent and no alternate-path refusal) preserve exact HTTP response semantics and ordinal/size fences. Remove `select_local_media`/source-dispatched adapter calls from API after core registration parity. |
| `http_media_adapters.py:107` Telegram metadata downloads bytes; `:117` RAW/METADATA source maps and `LocalMedia` class | Jan 24 | Declare metadata and raw separately; metadata uses persisted descriptor or native bounded metadata capability with no media fetch. Move remaining protocol operations to registered owned connectors; keep pure response projection as Rust/helper code rather than discard it. |

Specific prerequisite routes: `max_web.py:28,33,46` and
`vk_web.py:39,43,55` source-specific legacy staging/binding lookup.
Provider owners migrate these to common operations, including already-bound
draft rows; no changes to their `send_file` or native protocols in this
tracking commit. `matrix_max_media.py:17` and `messenger_max_media.py:88`
are native provider/media worker logic, not evidence of a fallback merely
because they are Python. Keep their safety and content limits in the
registered replacement. The previously marked `connector_draft.py` and
`local_draft_connector.py` work is already planned for Jan 10/17.

Acceptance: `tests/test_connector_unified_routes.py`,
`tests/test_connector_contract_external.py`,
`tests/test_http_api_max_attachments.py`,
`tests/test_http_api_telegram_attachments.py`,
`tests/test_vk_download_security.py`,
`tests/test_messenger_attachment_download.py`,
`tests/test_channels_download_connector_startup.py`.
Add a synthetic previously unknown provider fixture to demonstrate upload,
status, metadata and raw across HTTP/MCP without editing route selection.
Test second/missing index, exact size/hash, cross-tenant account and chat,
read-only grants, missing capability, stale source and unavailable connector.
Metadata must never trigger raw bytes; no alternate I/O on denial. Use
fixtures only and record real response parity, not unsupported-flag success.
Rollback: retain the old release artifact; switch account binding only as
an authorized deployment rollback, never runtime fallback for a failed
operation. A retained request/attachment identity remains stable.

## 2027-02-28: Rust file journal, draft counter-read and MCP file workers

| Current source (baseline line) | Deadline marker | Replacement |
|---|---|---|
| `messenger_uploads.py:25` MessengerUploads | Feb 28 | Rust file journal sharing the core durable writer. Keep logical expiry, request ID uniqueness, immutable filename/MIME/size/SHA, owner/source/thread binding, atomic one-action claim, scrubbed receipt; local stage/status/bind/data/consume preserve same behavior. |
| `draft_status.py:14` read_draft_status | Feb 28 | Rust draft query boundary against same journal, not an eventually consistent mirror. Preserve deterministic user/request draft identity; exact current body/status/attachment upload IDs/receipt. Absence after delete is current state only, not historical non-existence. |
| `mcp_files.py:22` indexed_download | Feb 28 | Rust bounded file resource/cache indexing with exact attachment identity, cache invalidation and authorization recheck after I/O. Resource retrieval must not reveal stale/grant-revoked content; do not key by bare provider ref. |
| `mcp_files.py:159` mcp_attachment | Feb 28 | Rust bounded presentation worker, same content block and extraction semantics. Preserve PDF/text/image/audio/video limits and external transcoder timeout/output-size checks; unsupported extraction explicitly reports unavailable, not fabricated content. Any retained specialized worker is a bounded subprocess behind the contract, not unbounded API fallback. |

Read-after-write proof: `userio.messenger.upload_status` reads the matching
local row by exact account, conversation, source and request ID, not provider
status. Staged/bound/expired/consumed/absent are distinct. On lost staging
ACK browser `upload-counter-read.mjs` only repeats the same immutable
request when authoritative absence is returned; a matching staged response
succeeds without another write. Bound or consumed states require reading the
existing action receipt. Remote upload/send is a separate provider effect:
native proof by original identity/receipt or provider history is required;
local staged bytes or an absent local row cannot establish remote delivery
or remote non-delivery. When the provider does not expose authoritative
receipt/history, implement that contract with its owner; never send a second
file to manufacture proof. Technical errors cannot substitute a false
successful receipt.

Acceptance: `tests/test_messenger_uploads.py`,
`tests/test_draft_counter_read.py`, `tests/test_public_draft_reconciliation.py`,
`tests/test_draft_retention.py`, `tests/test_connector_draft_send.py`,
`tests/test_mcp_files.py`, `tests/test_mesh_attachment_integration.py`,
`tests/test_mcp_local_ocr.py`, `tests/test_ai_media_boundary.py`,
`web/universal-userio-web/src/upload-counter-read.test.mjs`.
Extend synthetic tests: crash before commit, commit with lost ACK, retry
same ID, corrupt bytes/metadata, bound action changed, no duplicate row,
expired/consumed preserved, deleted draft versus sent receipt, concurrent
claim and wrong tenant, grants revoked mid-download, source replacement,
oversize raw bytes/extractor, no signed URL or secrets in public response.
Rust and Python read/backfill the same fixture DB; compare identities and
schema migration/rollback both directions. Rollback needs a pre-cutover
backup plus verified migration compatibility and a stopped/serialized writer,
not copying an old DB over fresh receipts. Do not delete old schema columns
or historic files until the core storage migration has its own verified gate.

## 2027-03-21: edge HTTP/MCP migration, keep existing browser semantics

| Current source (baseline line) | Deadline marker | Required replacement |
|---|---|---|
| `http_api.py:135` handler, nested UserIOHandler | Mar 21 | Rust edge routes in small modules with typed DTOs over same core ports. Preserve all supported public REST routes, status/body schema, CORS/CSRF/auth/session/service-token and personal vs scoped visibility, URL percent-encoding, raw range/download headers, stream/body limits, readiness and error handling. |
| `mcp_http.py:13` McpHttpEndpoint | Mar 21 | Rust authenticated MCP endpoint with existing session lifecycle, protocol version/header behavior and streaming/event semantics. |
| `mcp_transport.py:53` json_rpc_response; `:191` StdioJsonRpcTransport | Mar 21 | Rust JSON-RPC and stdio transport implementing the same tools/resources, schemas, notification handling, framing/output rules, subscriptions and errors. Account/user authorization and dispatch semantics stay in the common core. |

Do not rewrite browser UI to Rust solely for language uniformity. The
TypeScript `web/universal-userio-web/src/App.tsx`, attachment rendering and
conversation draft UI consume the same REST/MCP-facing DTOs and capability
flags. Browser tests must pass without special-case provider selects.
Existing Python MCP catalog/schema and dispatcher changes are core lane;
coordinate manifest/resource contracts rather than maintaining divergent
lists. Browser, HTTP and MCP should expose the same durable state and proof,
not independently choose providers.

Acceptance: `tests/test_http_api.py`, `tests/test_oauth.py`,
`tests/test_web_session_bridge.py`, `tests/test_mcp_surface.py`,
`tests/test_mcp_consumer_visibility.py`, `tests/test_mcp_files.py`,
`tests/test_connector_contract_external.py`, plus all earlier phase tests.
Test full authenticated route/schema snapshots (owner/read-only/scoped,
service and meeting recorder), grant revocation, malformed JSON-RPC,
MCP subscriptions/no notification response, SSE reconnect, stdio stdout
framing, binary streaming/range and quota, CORS/CSRF and no credential
disclosure. Use hosted integrated CI for full Rust/Web/container builds;
local checks use small synthetic tests only. New Rust modules maintain
the current 400-line warning/600-line hard file limit.

Rollout gate: first read/shadow fixtures, then authorized single-writer
deployment; no production dual-write, no real messages or phone tests.
Persist last eligible request/receipt identity, compare versioned schemas,
confirm same ports/endpoints and access control, and verify rollback with
the old known-good artifact against compatible storage. Do not mark a
route complete based only on successful build or mocked provider acceptance.
At date, remove the legacy runtime and stale deployment entrypoint, not
working native protocol adapters, public SDK clients, or browser UI.
If prerequisite work slips the scanner must remain red and the dependency
must be repaired, not silently move dates or bypass the check.

## Tracking evidence

Markers in owned Python files are comments only and leave parsed AST
unchanged. Current date scan and simulated post-deadline scan must show the
expected marker set. No runtime migration or provider verification is
claimed by this planning commit. The master roadmap and owner requirements
are maintained by the coordinating lane, not duplicated here.
