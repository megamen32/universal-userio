# Telegram Node/GramJS residual route inventory and retirement order

Scope: exact git source after registered typing and username-contact slices.
No current process, account, environment value, traffic or provider data
was inspected. **Source reachability is not deployed use.**

Current release source is Rust-only for the Telegram owner: Dockerfile
14–18,57–59 builds/copies userio-telegram-grammers; no Node Telegram copy or
npm install (other Node adapters remain separate). Container process example
deploy/containers/telegram-rust.process.example.json uses the Rust binary;
default process example omits Telegram until configured. Installer
scripts/container_release.py:62,139–145,2067–2089 maps the historical worker
name to Rust, rejects Node command and candidate containing /opt/userio-telegram-qr.
Historical recovery hashes deliberately recognize old Node deployments.
runtime.py:129–137 still prefers QR HTTP outbox only if USERIO_TELEGRAM_QR_URL
is configured, otherwise legacy in-process outbox; connector_bindings/
Messenger._provider prefer any exact registered account connector. Existing
QR worker README records the standalone unit was inactive on 2026-10-21,
not a current measurement. Do not claim the remaining Node routes are live.

44 distinct Node server.mjs path literals: 18 provider operations, 16
enrollment/account UI paths, 3 profile maintenance paths, 7 Dot/recovery
paths. Status below: C = conditional current in-repo legacy core consumer
(e.g. QR URL/credential/feature); U = legacy UI or documented operator/API
surface, no current core request found; X = external maintenance/callback
contract, current external consumer not verified. None are in the new
Rust-only container payload; all require a separately installed Node server.
Tests reference multiple routes, but test coverage alone is not runtime use.
Dates are exact existing REMOVE_AFTER markers, 'none' means no route marker.

## 18 provider operations

| Node path | Callsite / conditional reachability | Existing native equivalent or gap | Date |
|---|---|---|---|
| /admin/prepare | C adapters.py:491, Messenger._prepare_telegram_admin when no registered connector | Rust group_create phase prepare for basic groups only; channel/member admin parity missing | 2027-03-21 |
| /admin/execute | C adapters.py:498, legacy provider execute_telegram_admin | Rust group_create phase execute only, native member/channel operations missing | 2027-03-21 |
| /admin/status | C adapters.py:505, legacy readback | Rust group_create phase status exact original claim only; other admin status gap | 2027-03-21 |
| /button/prepare | C adapters.py:467, Messenger button action preparation | No registered Rust callback preflight | 2027-03-31 |
| /button | C adapters.py:478, Messenger button action | No registered Rust callback invocation/receipt parity | 2027-03-31 |
| /download | C adapters.py:_download_via_bridge, Telegram attachment/media consumers | Rust provider::download and lifecycle DownloadStored index 0 bounded subset; prove all media/index/metadata parity before deletion | none |
| /edit | C adapters.py:845, mirror execute_local | No ordinary-message native registered edit yet; scheduled edit is different | 2027-03-14 |
| /folders | C profile_sharing.py:_folder, owner profile_share folder metadata | No registered native dialog filter metadata/peer expansion; do not change sharing policy | none |
| /react | C adapters.py:795, mirror action | Rust current real gate absent (synthetic fixture only), local future exact set/clear proof not deployed | 2027-03-14 |
| /react/readback | C adapters.py:815, mirror counter-read | Native own selection proof missing from registered runtime; exact receipt not aggregate counts | 2027-03-14 |
| /read | C adapters.py:780, service.read_conversation human auto-read (stealth respected) | Local future read.ack uses native ReadHistory + exact GetPeerDialogs watermark; hosted parity required, unregistered fallback remains | none |
| /reconcile | C messenger_telegram_mirror.py:254,320; history/repair | Rust history_page::fetch/history.refresh and passive incoming repair, but mirror absence/tombstones, scan certificate and identity flags differ | 2027-02-14 |
| /resolve | C adapters.py:631 first contact + mirror username history | Rust contact_resolve::resolve registered username; new consumer method uses it; legacy phone import and typed errors remain distinct | 2027-02-14 |
| /send | C adapters.py:541,683 draft/anchored reply | Rust reply draft and scheduled::execute; native anchored/formatted Messenger source parity not fully enabled | 2027-03-14 |
| /send-attempt | C adapters.py:601, legacy durable status | Rust draft/schedule journals exist; shared delayed exact attempt receipt parity incomplete | none (same send family marker 2027-03-14) |
| /send-file | C adapters.py:759, approved upload | Rust media_send/schedule upload store; inline staged Messenger file and provider receipt/metadata still need parity | 2027-03-31 |
| /typing | C adapters.py:825, mirror execute_local | Local future actual native typing::Intent, TypingStored, existing /v1/execute gated default-off; hosted compile before cutover | 2027-03-31 |
| /upload-limit | C adapters.py:722 and mirror upload_limit | Rust staged limit is not exact account MTProto configuration/caption limits | none |

## 16 enrollment/account UI paths

| Node path | Callsite / status | Rust counterpart or gap | Date |
|---|---|---|---|
| / | U historical browser account page | server.rs account_page::show GET / or /telegram-qr/ | none |
| /account-card.mjs | U browser page asset; historical package recovery hash | Rust account_page HTML; keep historical hash source until no rollback requirement | none |
| /bot/enroll | U Node browser/manual Bot enrollment | Native existing QR owner enrollment is not bot-token enrollment parity | none |
| /bot/enroll-from-botfather | U legacy browser/owner BotFather enrollment | No native equivalent demonstrated | none |
| /bot/reconnect | U Node browser Bot reconnect | Native enrollment_http maps POST /bot/reconnect to confirm, not proof of full bot flow parity | none |
| /code | U Node HTML form | Rust QR confirmation flow; no explicit same phone code endpoint | none |
| /disconnect | C http_api.py:_disconnect_telegram_qr, credential slot exact legacy disconnect | Not Rust remove enrollment (cancel); connected account lifecycle/logout parity needs explicit existing account owner semantics | none |
| /import-session | U Node browser session import form | Rust candidate/native/handover key ownership import preparation, not same browser GramJS-string route | none |
| /login/code | U documented bearer operator login | Rust QR confirm, no same operator phone code contract | none |
| /login/phone | U documented bearer operator login | Rust QR login, no same phone code contract | none |
| /new | U Node browser new slot | Rust enrollment_http::begin QR | none |
| /password | U Node HTML 2FA form | Rust QR/login flow may need password but no same browser endpoint demonstrated | none |
| /phone | U Node HTML phone form | Rust QR begin, no direct phone parity | none |
| /remove | U Node browser relogin-required slot removal | Rust enrollment_http::cancel candidate only, not same stale-slot operation | none |
| /start | U Node browser start/resume slot | Rust verified native owner lifecycle/resume; no same slot route | none |
| /state | U Node browser polling, historical operational status | Rust enrollment_http::state + account_page, different slot/status schema | none |

## 3 profile maintenance paths

| Node path | Callsite / status | Rust counterpart or gap | Date |
|---|---|---|---|
| /profiles/cleanup | X exact legacy owner maintenance/revoked slot replacement cleanup, no core caller confirmed | Rust ownership/handover exists; no equivalent bulk profile cleanup route; no source ACL change | none |
| /profiles/configure | X legacy owner profile names/numbers and account registration maintenance | Rust account ownership not same profile management API | none |
| /profiles/logout | U Node browser owner profile logout | Rust connected account logout/lifecycle contract missing; enrollment cancellation is different | none |

## 7 Dot/recovery paths

| Node path | Callsite / status | Rust counterpart or gap | Date |
|---|---|---|---|
| /agent-deliver-callback | X external delivery callback receipt, Node journal; actual external route caller unknown | Existing Rust passive ingest and core agent delivery separate; no same callback receipt proven | none |
| /dot-group/reconcile-incoming | X Node group reconciliation owner route, test/maintenance | No equivalent registered Rust Dot group binding recovery | none |
| /dot-group/replay | X owner-scoped recovery with explicit approval file, external/manual caller unverified | No same Rust group recovery receipt path | none |
| /dot-group/settings | U Node browser fetch GET/POST, group delivery settings | No same native Dot group-settings contract; not MQTT or group-create | none |
| /dot/replay | X legacy per-Dot replay, external/manual caller unverified | No same native source replay path | none |
| /dot/resync | X legacy owner resync command, external/manual caller unverified | Native passive history repair is not full Dot resync state | none |
| /dot/resync-preview | X legacy owner preview, external/manual caller unverified | No same native Dot resync preview contract | none |

## Retirement priorities and safe deletion

1. Existing registered core provider parity: finish hosted native typing and
   original reply/media exact scope; then native message edit/reaction and
   delayed receipt reconciliation. Source-only test and user-level selector
   proof before dropping legacy outbox handlers. Resolve/download/history
   typed identity/media/coverage equivalence, not new guessed capabilities.
2. Actual remaining core legacy consumers: human read receipt,
   credential-bound disconnect/logout, upload limits/folders. Port exact
   existing semantics through native owner and registered common contract;
   no access/sharing policy expansion. These still reference legacy paths
   even though current container does not package Node.
3. Operator enrollment/profile and Dot-specific callback/recovery. Determine
   actual external dependencies from authorized usage evidence before
   deleting unsupported routes; use explicit equivalents where needed,
   retire only genuinely unused paths. Do not touch unrelated WhatsApp/
   Matrix Node adapters or separate Python voice runtime.
4. When above parity and usage are proven, remove Node server source,
   helper modules, legacy Python transport/configuration and CI ownership
   interoperability fixtures in a coherent retirement change. Preserve
   historical release rollback provenance by revision.

Safe immediate source deletion: obsolete standalone
deploy/userio-telegram-ingress.service (Node ExecStart) contradicts current
Rust-only container installer; no current in-repo installer reads that
file. Existing installed host units are untouched. The historical worker
name still maps to the Rust executable in container_release; preserve it.
Docs link to current Rust path, legacy Node README explicitly historical.
Keep server.mjs, helper modules and old release recovery hash references
until route consumers/ownership interop and rollback gaps close. CI
matrix-terminal-receipt.yml uses Node call-ipc tests; Rust ownership_process
fixture imports Node ownership/session locks. Removing directory wholesale
would break these tests/compatibility and might erase features with no
Rust equivalent. No current Node package manifest is tracked in that
directory, and no legacy installer activation is authorized.
