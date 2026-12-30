# Runtime reference

Universal UserIO is the canonical communications gateway, not only a messaging
inbox. It owns accounts, conversations, messages, attachments, history, calls,
meetings, source cursors, transport receipts and account-scoped API/MCP access.
Telegram voice, MatrixRTC, Telemost and cellular/SIM are separate capabilities.
Provider libraries/sidecars and UserIO Voice / AgentCall implement those transports.

Notice Place is the separate notification/question application: it owns contact
policy, escalation, quiet hours and canonical human decisions, and uses UserIO
for actual communications. Agent-initiated operator calls enter Notice Place's
API/MCP; ordinary message clients continue to use UserIO directly. Asterisk and
GSM2SIP are cellular transport components, not prerequisites for every channel.
Read [the canonical ownership contract](COMMUNICATIONS-ARCHITECTURE.md) before
adding a route, caller, service, phone adapter or documentation claim.

[Short README](../README.md) · [User guide](README.md)

This reference follows the current canonical contracts. Provider capabilities
and authorization remain account-specific. Historical test results are retained
in the dated documents linked by the documentation index.

## Agent Plugin 1.0

Universal UserIO is also a portable [Agent Plugins 1.0](https://agent-plugins.org/specification/) package. Point a compatible client at:

```text
https://github.com/megamen32/universal-userio
```

The package declares the remote MCP endpoint `https://msg.bezrabotnyi.com/mcp`. Authentication is client-managed; keep the bearer token in the client's secret/config store, not in the plugin repository.


## MCP first

Run `python -m universal_userio` to expose a stdio MCP server. Its primary
tools list unread messages, read a conversation, mark messages seen, create or
edit drafts, explicitly approve-and-send an exact draft, and delete only the
local UserIO copy. `userio.ai.propose` is the separate opt-in model tool.

No MCP tool claims remote provider edit/delete unless that account's adapter
declares and implements the capability; UserIO never silently deletes provider
data.

The deployed service exposes the same JSON-RPC surface at `POST /mcp`. It
returns JSON normally and SSE when the client sends
`Accept: text/event-stream`. Every request requires a user bearer token. The
legacy `USERIO_API_TOKEN` remains a service-account token mapped to the seeded
owner, so existing exmanager configuration keeps working.

Airlock agents can use the same endpoint as a callback-only MCP. Because the
current Agent SDK callback exposes tool calls rather than MCP resource
subscriptions, `userio.workspace.poll` provides durable, user-scoped inbound
events with an explicit cursor and never marks a message seen. See
[docs/airlock.md](airlock.md) for identity, polling and exact-approval
requirements.

```text
provider adapters / sidecars -> Universal UserIO -> provider adapters / sidecars
              ingress + subscribe        send only after per-user policy + approval
```

## MVP contract

1. `universal.inbox.message.v1` becomes one durable conversation message.
2. An AI provider produces a draft, never a delivery.
3. A human approves or rejects the draft.
4. Only approval may call the conversation provider's direct outbox.

The business control plane adds identity mapping (`channel external ID → person`)
and a per-person/channel reply rule. Modes are `suggest` (draft only),
`approve` (draft awaiting human confirmation), and `auto_send` (a configured
business rule permits immediate delivery through its scoped Outbox route).
An AI provider may return several independent drafts for the operator to pick
from; approval is tied to one selected draft.

Provider integrations declare `read` and `reply` capabilities. A VK or
WhatsApp Web browser worker owns its browser session and translates UI actions
to/from these contracts; UserIO sees the same conversation API as Telegram or
Matrix.

### Android SMS Gateway adapter

Set `USERIO_SMS_GATEWAY_URL` and `USERIO_SMS_GATEWAY_TOKEN` to a private
[Android SMS Gateway](https://github.com/megamen32/android-sms-gateway) instance.
For user-owned phones, the public `/connect-phone` form enrolls a per-user
device-only token before APK traffic. The same APK works rooted and unrooted.
See [phone onboarding](PHONE-CONNECT.md). The separate configured native-root
ingress supports full system SMS history and continuous cursor synchronization.
Opening `sms` reads durable conversations and may reconcile retained gateway SMS. `userio.channels.send_draft` still only creates a draft; only
`userio.draft.approve_send` sends the exact text through the Android device.
The gateway reports command acceptance by Android, not carrier delivery. By
default the channel is bound to the UserIO owner; set `USERIO_SMS_USER_ID` to
another user's id only after binding that user's `sms` channel route.

The two services are intentionally independent: deploy the gateway first on
localhost, add its normal API token to UserIO's private environment file, then
restart UserIO. Do not put either token in a route map, browser extension, or
MCP call.

### MAX (oneme.ru) adapter

MAX personal accounts have no official API, so the `max` channel speaks the
current public web client binary WebSocket transport (`wss://api.oneme.ru/websocket`,
header version 10 and MessagePack). Reuse an authorized personal session and
its exact stable device ID. Existing Android sessions were verified on the
previous JSON transport; compatibility with the current endpoint requires
an authorized live check, not an automatic new login or token replacement. Set `USERIO_MAX_TOKEN`
and `USERIO_MAX_DEVICE_ID` in the protected environment; optionally point
`USERIO_MAX_SOCKS` at a `host:port` SOCKS5 proxy to egress from the phone's
mobile IP. The `userio-max-ingress` service keeps one logged-in session,
imports up to 100 recent messages per chat on startup and reconnect (`--backfill N`),
preserves outgoing messages, provider time, media references and exact chat IDs
(including Saved Messages chat `0`), and streams new DISPATCH events into
normal UserIO conversations. The history catch-up is bounded, not a complete
archive of arbitrarily long outages. Older history needs explicit pagination.
`userio.channels.send_draft` still only creates a draft; only
`userio.draft.approve_send` sends the exact text through MSG_SEND, and the
client reports server acceptance, not the peer's device delivery. Bind the
channel to the owner by default; set `USERIO_MAX_USER_ID` to another user's id
only after binding that user's `max` channel route. Keep the session token in
UserIO's private environment file only. Install with the `max` extra
(`websocket-client`, `msgpack`, `lz4`).

The native ingress is bounded to 96/128 MiB, swap 0, one CPU and 16 tasks.
Set `USERIO_MAX_MANUAL_APPROVE_ONLY=1` for the owner and enable
`userio-max-ingress.service` after a verified rollback-first release. Authorization
failures reconnect with bounded backoff; they do not silently reauthenticate.
The unofficial protocol may change; see the current MAX milestone research.

## Universal channel adapters library (`universal_userio.channels`)

One adapter codebase for Telegram, email (SMTP/IMAP), WhatsApp (Baileys
bridge), SMS (Android gateway) and VK (browser worker), usable **in-process
from any project** and wrapped by the UserIO service itself. Spec:
`docs/2026-09-03-universal-adapters-spec.md`. The core contracts
(`ChatPort`/`Channel`, `ChatMessage`, `ChatSummary`, `DownloadedMedia`, `Contact`, the
`Chat*Error` hierarchy, `AdapterNotSupported`) are stdlib-only and were ported
from the battle-tested AutoSellBot contracts; install extras only for the
platforms you use:

```bash
pip install -e /path/to/universal-userio            # core (stdlib only)
pip install -e '/path/to/universal-userio[telegram]'  # + telethon/pydantic
```

```python
from universal_userio.channels.telegram import TelegramAPI      # userbot (OpenTele2/Telethon)
from universal_userio.channels.email import EmailChannel        # smtp-imap, stdlib
from universal_userio.channels.whatsapp import WhatsAppChannel  # Baileys HTTP bridge
from universal_userio.channels.sms import AndroidSmsChannel     # Android SMS Gateway
from universal_userio.channels.vk import VkChannel              # reader/sender injection

adapter = TelegramAPI(my_client)          # inject your own client, or
adapter = TelegramAPI.from_env()          # USERIO_TELEGRAM_* / TG_* credentials
messages = await adapter.read_chat(chat)  # one async ChatPort for every platform
```

Every adapter declares `platform` and exact `capabilities` from
`AdapterCapabilities`. Besides messaging, the stable contract includes
`download`, `upload`, contact CRUD and add/remove-contact-from-group. An
operation outside the declared set raises `AdapterNotSupported` before the
provider is called. Telegram implements the complete contact/file surface;
email also exposes attachment `download`.

### Telegram session provisioning (QR login, two proven originals)

Interactive terminal QR — the overpod/mcp-telegram UX (QR-only, no phone
number; 2FA password answered locally, never persisted):

```bash
python -m universal_userio.channels.telegram_login          # ~/.userio/telegram.session
USERIO_TELEGRAM_API_ID=… USERIO_TELEGRAM_API_HASH=… \
USERIO_TELEGRAM_2FA_PASSWORD=… python -m universal_userio.channels.telegram_login /path/s.session
```

Scan the QR with Telegram > Settings > Devices > Link Desktop Device; the
session file is written with owner-only permissions and reused via
`USERIO_TELEGRAM_SESSION`.  For farms, `create_independent_session_via_qr()`
(ported from TelegramAuto/TGC `qr_session_login.py`) mints fresh independent
sessions from one authorized client via `auth.acceptLoginToken` — no camera,
no SMS, no reCAPTCHA wall, no `AUTH_KEY_DUPLICATED`.

For a Telegram account registered in UserIO, connect through the UserIO Telegram
account page. QR, phone and imported sessions converge on the QR connector's
single stored GramJS session. To migrate another format, run the local
[`tg-convert`](https://github.com/megamen32/tg-convert) CLI with
`--to gramjs-string --print`, then paste that output into the protected import
form. Stop the old client before importing: a copied auth key must not be active
in two clients. `TelegramAPI.from_env()` and `LiveTelegramOutbox` remain useful
for standalone single-account adapters, but must not run the same auth key as a
registered UserIO account.

Environment (all optional, read one step from env/`.env`, never stored in
routes or code):

| Adapter | Variables |
|---|---|
| telegram | `USERIO_TELEGRAM_API_ID/API_HASH/SESSION/PROXY` (fallbacks `TG_API_ID/API_HASH/SESSION`, `TG_PROXY`) |
| email | `USERIO_SMTP_HOST/PORT/USER/PASSWORD`, `USERIO_IMAP_HOST/PORT/USER/PASSWORD`, or shared `USERIO_EMAIL_ADDRESS` + `USERIO_EMAIL_PASSWORD` |
| whatsapp | `USERIO_WHATSAPP_BRIDGE_URL` (default `http://127.0.0.1:30100`); bridge sidecar: `deploy/whatsapp-bridge/` |
| sms | `USERIO_SMS_GATEWAY_URL`, `USERIO_SMS_GATEWAY_TOKEN` |
| vk | injected `reader`/`sender` callables (extension-owned delivery) |

Service integration uses provider-owned transports directly. Telegram can use
the QR sidecar or `LiveTelegramOutbox`; Gmail uses Himalaya; SMS uses the Android
gateway. Providers without a configured `reply` capability fail closed.

Gmail ingestion prefers the MIME `text/plain` part. When a sender provides only
HTML, UserIO converts headings, paragraphs, table cells, button/link labels and
image alternative text into readable plain text while discarding scripts,
styles, hidden tracking content and link targets. The subject is stored with the
readable body so downstream agents never have to infer it from an HTML shell.

## Boundaries

- UserIO owns canonical ingress, cursors, deduplication, identity, conversations, drafts and per-user policy.
- `userio_adapter_sdk` is the stable provider-neutral dependency boundary.
- Provider libraries/sidecars own provider credentials, sessions and direct delivery.
- NoticePlace owns system/agent notifications and escalation only; ordinary human replies never route through it.

## Minimal API

`POST /auth/login` accepts `{"username":"…","password":"…"}` and issues a
user bearer token. An owner can create a user with `POST /v1/users` or
`userio.users.create`; both return the initial token once. Passwords are stored
only as salted PBKDF2-SHA256 hashes, while API tokens are stored only as
SHA-256 digests.

On startup, a gitignored `.env.owner-seed` containing
`USERIO_SEED_USERNAME` and `USERIO_SEED_PASSWORD` creates or updates the
service owner. Its values are never logged. Set `USERIO_OWNER_SEED_FILE` only
when the private file lives elsewhere.

`POST /v1/messages` accepts a canonical `universal.inbox.message.v1` envelope
and a configured `route_id`. It returns a proposed draft; it never sends a
reply.

`POST /v1/drafts/{draft_id}/approve` is the single send authority. The
conversation's registered provider/account selects a deployment-owned direct
outbox; a caller cannot supply an arbitrary destination, credential or URL.

`GET /v1/conversations/{conversation_id}` returns durable history and draft
state. All endpoints require a UserIO bearer token.

The unified MCP tools are `userio.channels.list`, `userio.channels.read`,
`userio.channels.download`, and `userio.channels.send_draft`. Mail, Telegram,
WhatsApp, and VK wrappers share that contract. `send_draft` only creates a
user-scoped proposed draft; `userio.draft.approve_send` with exact
`confirm: true` remains the sole delivery authority. Unsupported provider
features return `not supported by adapter`.

Automatic workspace processing is user-scoped. Direct chats are enabled by
default; groups, channels, unknown Telegram peer types, and Telegram bot
dialogs are disabled. Read
the defaults with `userio.workspace.policy.get`, change a category with
`userio.workspace.policy.set_default`, and inspect known chats with
`userio.workspace.policy.chats.list`. Each chat lists its connected account,
immutable Telegram peer ID, current title, and conversation kind. Use
`userio.workspace.policy.chats.set` with a known `conversation_id` and
`action: "allow"`, `"ignore"`, or `"inherit"`; `inherit` follows the category
default. `userio.workspace.policy.evaluate` explains the current decision and
policy revision. Use `userio.workspace.policy.telegram_bots.set(enabled)` as
the dedicated user-scoped toggle for future Telegram bot-dialog notifications.
Re-enabling never replays bot messages received while disabled. While the bot
toggle is off it also suppresses bot-authored messages inside otherwise allowed
groups. An explicit ignore always denies. Existing
`userio.workspace.exclusions.list/add/remove` tools remain aliases for ignoring
and then inheriting a chat. These rules affect automatic `workspace.poll`,
`workspace.claim`, and the Telegram agent-deliver timer. Messages remain in
the local archive. Enabling a category or chat applies only to future arrivals;
historical disabled events do not flood workers. The optional
`telegram_direct_only` claim flag is a further restriction, not the main
policy. Telegram account plus numeric peer ID identify an inbound chat;
display names are never used as policy keys. A connector's configured
agent-deliver chat IDs may narrow delivery further and must be full signed
Telegram peer IDs (for example `-100123`, not `123`); startup reconciliation
stores old messages without creating claimable workspace work.

Importance triage is enabled per user by default with `threshold=0.75` and
`min_confidence=0.65`. `userio.workspace.triage.get/set` manages those values;
disabling triage restores legacy notify-all behavior while reply delivery still
requires a durable selected draft. The service-only
`POST /v1/workspace/triage` classifies one eligible event in one bounded JSON
model call. Conversation context limits are owned per user by UserIO: the
default first pass is three preceding messages and 1,000 tokens, while Fast
Agent may call `read_more_context` up to the configured adaptive ceilings. The
authenticated `GET/POST /v1/preferences/context` surface plus the `Контекст и
кэш ИИ` web setting control those limits and the summary cache. Direct Telegram
dialogs are summarized by default; Gmail/email, groups, channels, and other
channels stay off until explicitly enabled. Summaries are user-scoped, bounded,
retained according to policy, refreshed incrementally, and injected into triage.
UserIO excludes the current message from raw history, retains preceding messages
chronologically, and applies the same bounded context to importance triage,
reply drafts, workspace claims, and deep analysis. Downstream agents consume the
formed `recent_context` without a second context store.
Results and zero to two suggested reply snapshots are durable and idempotent by
`(event_seq, request_id)`.

Only `decision=notify` is intended for an immediate operator card. Ordinary
model errors remain `pending` and retryable without a notification; after the
third failed model attempt they become terminal `review` work for a digest or
manual inspection. Narrow
local safety/VIP signals may fail open as a notify card without reply drafts;
the card can still offer deeper analysis and importance feedback. Sending one
returned draft uses `POST /v1/workspace/triage/<seq>/send` with the exact
`request_id`, `draft_id`, `actor`, and `confirm:true`. UserIO rechecks the live
chat policy and stored draft snapshot before provider I/O; an uncertain
provider outcome is never retried. The sibling `/deep` and `/feedback` routes
record operator actions, and `userio.workspace.triage.feedback` exposes
`important`, `not_important`, and `ignore_chat` through MCP.

### Секретарь в веб-интерфейсе UserIO

Секретарь — часть существующего UserIO на `msg.bezrabotnyi.com`, а не отдельное
приложение. В открытом диалоге владелец видит приоритет, причину и рекомендуемое
действие для последнего входящего сообщения. Кнопка «Оценить важность» использует тот
же адаптивный контекст и кэш резюме, что и workspace triage. «Подробный анализ»
создаёт один идемпотентный запрос, привязанный к точным `conversation_id`,
`event_seq`, source/account/peer и исходному triage request. UserIO сохраняет
его состояние, неизменяемые `session_id`/Agent Herder URL и конечный результат,
поэтому веб-интерфейс может безопасно опрашивать статус после перезагрузки.

Браузер работает только через обычную owner SSO-сессию UserIO:

- `GET /v1/conversations/<id>/secretary` читает разбор и статус;
- `POST /v1/conversations/<id>/secretary/triage` запускает обычный разбор;
- `POST /v1/conversations/<id>/secretary/deep` принимает глубокий разбор.

Внутренний воркер с service-account token читает
`GET /v1/workspace/secretary/deep-jobs` и обновляет конкретную работу через
`POST /v1/workspace/secretary/deep-jobs/<job_id>/progress`. Service token,
provider credentials и prompt не возвращаются в браузер. Воркер сначала
атомарно закрепляет работу запросом `phase=accepted` с обязательным
`worker_id`; только тот же воркер может передать `running` с парой
`session_id`/`session_url`, а затем `completed` или `failed`. Ссылка принимается
только в строгом виде `https://agent.bezrabotnyi.com/#/session/<encoded-key>`:
ровно один percent-encoded сегмент без `/` и некорректных `%`-последовательностей.
После первой привязки worker/session/URL не могут быть заменены. Существующий Telegram/NoticePlace поток
остаётся отдельным потребителем тех же workspace triage контрактов и не
меняется. Внешняя интеграция ограничена этим тонким API-адаптером.

После ошибки «Повторить глубокий разбор» создаёт новую попытку с новым job ID
и новой именованной сессией Fast Agent. Предыдущая ошибка и привязка воркера
сохраняются. Retry передаёт точный `retry_of_job_id`; повтор того же запроса
возвращает его существующего преемника, даже если тот уже завершился ошибкой.
Третью попытку можно создать только отдельным retry именно второй попытки.
Source/account/peer зафиксированы в job, и изменение привязки до запуска
завершает его ошибкой без inference. Ошибка загрузки панели видна с кнопкой
повторной загрузки; старый GET не может затереть результат запуска.

### ChatGPT CDP adapter

`chatgpt` is a channel backed by [chatgpt-cdp-mcp](https://github.com/megamen32/chatgpt-cdp-mcp). Install that project and its **local, authorized** CDP driver separately, then configure the UserIO service with:

```ini
USERIO_CHATGPT_CDP_MCP_COMMAND=chatgpt-cdp-mcp
CDP_CHAT_DRIVER_MODULE=/opt/chatgpt-driver.mjs
```

The adapter keeps a single local stdio session so its opaque chat references remain page-bound. It exposes `userio.channels.list/read/send_draft` for `channel: "chatgpt"`; `userio.draft.approve_send` then invokes `send_message` with the MCP's exact confirmation and the UserIO draft ID as its one-shot idempotency key. It never copies browser credentials.

`POST /v1/identities` and `POST /v1/reply-rules` administer the control plane;
`GET /v1/inbox` returns unread cross-channel messages, and
`POST /v1/inbox/seen` marks one canonical source message as seen.

`GET /` opens the dashboard for a signed-in user and the public landing for
an anonymous user. `/welcome` always opens the landing; `/docs/` serves the
credential-free guide. The cabinet has a return link to the landing. The same UserIO username/password used by OAuth creates an HttpOnly,
SameSite dashboard session; every `/v1/*` request is scoped to that user.
New users can self-register at `/signup`; registration creates a normal
isolated `user` account and signs the browser in without issuing a bearer token.
OAuth dynamic client registration remains separately available at `/register`.
Bearer tokens and the authenticated internal reverse-proxy seam remain
available for non-browser integrations.

## Подключение к ChatGPT как коннектор

1. Опубликуйте сервис через reverse proxy по **HTTPS**. Рабочий адрес:
   `https://msg.bezrabotnyi.com/mcp` (локально UserIO по-прежнему слушает
   `127.0.0.1`). Proxy должен передавать `Host` и `X-Forwarded-Proto: https`.
2. Создайте отдельного пользователя UserIO с паролем. Owner также должен
   привязать этому пользователю разрешённые server-side `route_id`; обычный
   пользователь не может выбрать чужой маршрут.
3. В ChatGPT добавьте custom connector с URL
   `https://msg.bezrabotnyi.com/mcp` и выберите OAuth. Ничего вручную
   регистрировать и копировать в поле API key не нужно: ChatGPT сам получит
   `/.well-known/oauth-protected-resource`, метаданные RFC 8414 и создаст
   динамический клиент RFC 7591.
4. В открывшемся popup войдите логином и паролем этого пользователя UserIO и
   подтвердите доступ. Провайдер применяет authorization-code flow с PKCE S256;
   access token живёт 3600 секунд, refresh token ротируется автоматически.

OAuth выдаёт единственный v1 scope `userio`: это полный доступ к каналам,
сообщениям и черновикам **только данного пользователя**. Токены, коды,
refresh-токены и client secrets в БД не хранятся открытым текстом. Legacy
`USERIO_API_TOKEN` и персональный bearer login остаются совместимыми для
exmanager и ручной интеграции, но для ChatGPT следует использовать OAuth.

## AI boundary

The current HTTP runtime uses `FastAgentDraftGenerator` with native
`ToolAgent`/`ToolRunner` from Fast Agent0.10.43, in Python3.12+. The fallback
`OpenAICompatibleDraftGenerator` remains a library implementation, not the
selected production runtime. UserIO forms recent context, controls bounded
`read_more_context`, owns summary caching and stores exact drafts/results.

Text uses the configured model (`MiniMax-M2.7` in the current deployment);
account-scoped hydrated images use the configured image model (`MiniMax-M3.1-Flash`).
The model receives conversation content, not provider/outbox credentials or
browser-session data. The separate deep-analysis worker owns its native agent
session and reports results through the existing job API.

## Accounts and browser workers

`POST`/`GET /v1/accounts` maintain provider accounts as business capabilities:
`read`, `reply`, enabled state, and an opaque `credential_ref`. A VK or
WhatsApp Web worker receives that reference through deployment-owned capability
binding and returns its own receipt. UserIO and the AI never receive browser
cookies, an automation handle, or raw credential material.

### VK Web sidecar (browser extension)

`extensions/vk-inbox/` is a Chrome MV3 connector that runs **inside the user's
already-logged-in VK Web browser**. It is a true sidecar: it does not hold VK
credentials or cookies on the UserIO side, it only translates the live VK Web
DOM into the same `universal.inbox.message.v1` envelope the rest of UserIO
sees.

Responsibilities:

- Capture every visible chat and message in real time (`MutationObserver` on
  `[data-testid="me_convo_list"]`, `.FCThumb`, and the open conversation).
- Index them locally (IndexedDB) so the popup can search across all messages.
- Forward each capture to `POST /v1/messages` with the configured `route_id`.
- Send messages: types text into the active composer and clicks the VK send
  button, then logs the outbound message locally with `direction: "out"`,
  `status: "sent"`. No provider credential ever leaves the browser profile.

Install once per machine where the user wants VK Web capture (typically the
operator's own machine — not a shared server):

```
cd extensions/vk-inbox
./scripts/build.sh                      # rebuilds static zips
# Then in the target Chromium:
#   1. open chrome://extensions, enable Developer mode
#   2. Load unpacked -> select extensions/vk-inbox/
#   3. open the extension options, set endpoint + route_id
```

The service serves the packaged zips at `/vk-userio-extension.zip` and
`/vk-userio-extension-mv3.zip` for clients that prefer drag-and-drop
downloads over a local checkout. Both zips are produced from the same
`extensions/vk-inbox/` source tree by `extensions/vk-inbox/scripts/build.sh`.

See `extensions/vk-inbox/INSTALL.md` for the full install procedure and
`extensions/vk-inbox/README.md` for the connector's own notes (DOM selectors,
IndexedDB schema, security boundary).

### Universal site collection agent (same extension, v0.3+)

The same extension is also a generic site-data collection agent. The operator
publishes tasks to `/var/lib/universal-userio/collect-tasks.json` (a JSON
list; `USERIO_COLLECT_TASKS_FILE` overrides the path):

```json
[
  {
    "id": "sitecart-orders",
    "title": "SiteCart orders",
    "site": "https://admin.sitecart.ru",
    "active": true,
    "every_sec": 300,
    "recipe": {
      "kind": "fetch",
      "url": "https://admin.sitecart.ru/api/orders?limit=20",
      "method": "GET",
      "headers": {"Accept": "application/json"},
      "credentials": "include",
      "response": "json"
    }
  }
]
```

Installed agents poll `GET /v1/collect/tasks` once a minute, execute each due
task as a real `fetch` from the browser — so `credentials: "include"` sends the
user's own logged-in session cookies, which is the entire point — and POST
`universal.collect.result.v1` envelopes to `POST /v1/collect/results`. The
operator reads results back via
`GET /v1/collect/results?task_id=…&limit=…`; every result is appended to
`/var/lib/universal-userio/collect-results.jsonl`
(`USERIO_COLLECT_RESULTS_FILE` overrides). Editing the tasks file takes effect
on the next poll — no restart. Only `kind: "fetch"` recipes exist today;
DOM-scraping recipes and a per-extension transfer history are deliberately
deferred follow-ups.

Trust boundary: tasks come only from the configured UserIO endpoint, and
results go only back to it. The extension never sends site cookies or tokens
to UserIO — only the fetched response payloads. See
`extensions/vk-inbox/collect-tasks.example.json` for a starting template.

## Run

Copy `.env.example` into deployment-owned secret configuration and set the
UserIO API token plus AI/provider credentials used by the adapters you enable.
Then run `universal-userio`. The service binds to `127.0.0.1:18093` by default;
publish it only through an authenticated internal ingress.

`deploy/universal-userio.service` and `deploy/INSTALL.md` provide the
loopback-only systemd deployment contract.

## Provider ingress

Gmail, Matrix and SMS ingress workers normalize provider events and send them
directly to `POST /v1/messages`. Telegram and WhatsApp QR sidecars do the same
while retaining ownership of their provider sessions. UserIO acknowledges and
deduplicates the canonical message before the provider cursor advances.
`route_id` is policy metadata inside UserIO; it no longer maps to NoticePlace.

### Personal Telegram delivery: refused vs uncertain

The telegram-qr connector is the only process that holds a Telegram session, so
an approved personal reply becomes `POST /send` with the exact `account_id` and
the `slot` the store pins for that account (`telegram-qr:<slot>`). The connector
never falls back to another account.

Before the request, UserIO proves in the **connection phase** that the connector
is accepting connections. A refused connection or a failed name resolution
means the connector accepted nothing, so the request was never submitted and
the durable claim is released for an exact retry. Every later transport failure
stays uncertain: the connector may have accepted the request and died before it
answered.

Its answer decides the state of the draft claim:

| Connector answer | Meaning | UserIO state |
|---|---|---|
| `4xx` + `submitted:false` (`account_relogin_required`, `account_not_connected`, `chat_not_known`) | refused before any provider call; delivery is impossible | claim released back to `proposed`, owner gets an actionable message, exact retry allowed |
| connection refused / name resolution failed before the request | the connector accepted nothing; delivery is impossible | claim released back to `proposed`, exact retry allowed |
| `5xx` / `408` / `429` / request-phase socket error (`submitted:"unknown"`) | may arrive with the message already on the wire | claim kept in `sending`, never replayed, further approval refused with the stable code `delivery_outcome_unknown` |

An empty or missing `slot` still routes by `account_id` alone. A live GramJS
`isUserAuthorized()` collapses every provider error to `false`, so the connector
asks `updates.getState` directly (`deploy/telegram-qr-connector/session-auth.mjs`)
and marks a revoked session `relogin-required` with a 15 minute backoff instead
of reconnecting every 30 seconds. A revoked session needs a fresh owner login;
no code path can restore it, and no send can pass through it meanwhile.

### Resolving an uncertain Telegram delivery

An uncertain attempt is never resolved from a message body. The connector
journals every approved attempt (`deploy/telegram-qr-connector/send-attempts.mjs`)
and binds the attempt id — UserIO's draft id — to the provider message id, to a
refusal before provider IO, or to the honest in-flight state. It also makes an
approved send idempotent: a repeated attempt id returns the recorded receipt
instead of sending again, and an attempt that may already be on the wire is
never replayed.

`userio.draft.reconcile_delivery` (and `POST /v1/drafts/<id>/reconcile-delivery`)
reads that journal and answers one of:

| Journal state | Meaning | UserIO state |
|---|---|---|
| `sent` | the provider message id is known for this exact attempt | draft `approved` with the durable provider receipt |
| `refused` | the connector refused before any provider call | claim released to `proposed`, exact retry allowed |
| `pending` / `unknown` | the outcome is still undecided | claim kept in `sending`, retry stays blocked |
| `absent` | the journal has no record at this instant; the original request may still be queued or in flight | outcome stays unknown and retry stays blocked |

UserIO runs a bounded background checker for persisted Telegram drafts whose
status is `sending` or `delivery_unknown`. It reads the same draft-id journal;
it never calls the send endpoint. The first check is scheduled five seconds
after the durable claim, followed by backoff (30 seconds, 2 minutes, 10
minutes, 30 minutes and 2 hours); after that, unresolved attempts continue to
be checked every 2 hours. A provider `Retry-After` overrides the shorter
interval. After six inconclusive checks the visible status becomes
`delivery_unknown`, while automatic read-only checks continue on the same
attempt. The attempt remains blocked from resend, and the existing
**Проверить доставку** action can still resolve a later exact receipt.
Proposed drafts are never put in this queue.

Only an exact journal `sent` record with a valid provider message id and
matching Telegram account and peer becomes `approved`. Only an explicit
connector `refused` record (or the pre-request connection check proving no
request bytes were submitted) becomes `proposed`. Neither elapsed time, an
absent journal entry nor a bounded history no-match proves non-submission.
Each automatic and manual check stores the prior/final state, reason, attempt
id, whitelisted provider record fields and check time in a durable reconciliation
history. Conversation reads expose that delivery metadata separately from
`context_status`, which only describes whether the original reply context is
still present/current. Concurrent workers use SQLite leases and an attempt
generation; expired workers cannot apply stale results.

Both the MCP approve path and the reconcile path require the complete draft
snapshot (`expected_text`, `expected_chat_id` and `expected_attachments`). A
partial snapshot cannot prove the draft did not change since it was reviewed,
and an absent snapshot would approve whatever the draft says at that moment.

## Current web behaviours

Human-authored text uses `POST /v1/conversations/<id>/send` and sends after the
user's normal web action. AI suggestions remain drafts and explicit approval
is required. MAX repeated edits are bound to the same provider ID and expected
previous body; removing a URL removes its old preview. Group labels use actual
Telegram first/last/username or MAX contact metadata, with honest missing-name
fallback.

Per-user reading preferences default to automatic acknowledgement of visible
messages. Stealth opt-out persists; provider acknowledgement is supported only
where the adapter declares it. Background processing does not mark every message
read. Phone histories group calls by account/verified peer, retaining each
start/end event. Unverified old targets remain archived rather than guessed.

See [reading](guide/reading.md), [drafts](guide/drafts.md),
[phone/calls](guide/calls.md), and [all documents](README.md).

## Retained-history search

One existing channels.list search mode and HTTP/web share the same current-user
text/vector core, source revalidation and optional Qdrant/embedding settings.
One supervised bounded search-index process prioritizes opted-in work sources
then resumes the personal archive. [Contract and setup](history-search.md).
