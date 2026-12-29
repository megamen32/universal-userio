# Historical Node Telegram ingress compatibility reference

**Retired standalone installer:** current container packaging builds the
[Rust Telegram connector](../../connectors/telegram-grammers/README.md) and
refuses a Node Telegram process. The historical standalone Node systemd unit
is no longer distributed. This document records the compatibility server
source for existing legacy consumers and rollback/reference tests; it is not
an instruction to launch a second account owner. Current deployment state
must be checked independently.

The legacy long-lived ingress worker was not a QR-only sidecar. It has two
surfaces in one process:

1. **Login leg** — QR / phone login pages that mint GramJS sessions into
   `/var/lib/universal-userio/telegram-qr/sessions/account-N.session` and
   register the account with UserIO (`POST /v1/accounts`).
2. **Ingest leg** — one connected client per saved session: backfills the
   recent top dialogs and pushes incoming and outgoing messages into the UserIO inbox
   (`POST /v1/messages`, schema `universal.inbox.message.v1`), plus live
   `NewMessage` and `EditedMessage` events and a 5-minute reconciliation
   backfill. Edited messages are re-posted under the same message id with the
   provider `editDate`, and never reschedule agent delivery.

Canonical source: `/home/roomhacker/agents-projects/universal-userio/deploy/telegram-qr-connector/` on
server-100. `/opt/userio-telegram-qr/` is only the installed Node runtime and
dependency directory; it is never a competing source of truth.

`TELEGRAM_HTTP_PROXY_URL` selects an explicit HTTP CONNECT proxy for the existing
GramJS clients. Unset retains the existing SOCKS/MTProxy/direct configuration.
It changes transport, not saved sessions, API credentials, account selection
or read receipts.

The deleted standalone unit was named `userio-telegram-ingress.service`,
with historical alias `userio-telegram-qr.service`. The current container
installer maps the worker name to the Rust binary; it does not install this
Node unit. QR/phone login at `/telegram-qr/` was the legacy account-enrollment
UI inside the ingress worker.

New-message handlers are attached before any historical reconciliation.
Backfill is deliberately text-only so a stale voice/media download cannot
block live ingestion. `/state` exposes the actual `telegram:<id>` account and
the last successful sync timestamp without exposing session credentials.

## Operator-assisted code login

The enrollment surface also exposes bearer-protected JSON endpoints for an
operator who can already read the account's official Telegram service chat
through an independent authorized client:

- `POST /login/phone` with `{ "phone": "+79990001122" }` starts a new,
  independent login slot and returns its `account-N` id;
- `POST /login/code` with `{ "slot": "account-N", "code": "12345" }`
  completes the Telegram-delivered code prompt.

The phone/code endpoints never import or copy another client's auth key; they
mint an independent GramJS session stored with mode `0600` under the ingress
state directory. The browser QR and phone forms remain available alongside the
separate authenticated import form below.

## One UserIO session owner

QR login, phone login and the authenticated **Import existing session** form all
end with one stored GramJS session in this connector. To import another format,
convert it locally with the owner's [`tg-convert`](https://github.com/megamen32/tg-convert)
CLI (`tg-convert input.session --to gramjs-string --print`) and paste the result
into the protected UserIO account page. The converter runs locally; UserIO never
uploads the source file to a conversion service. The connector authenticates the
converted session, rejects duplicate accounts already present in UserIO, closes
the validation client, then stores and reconnects that same session under its
existing private session directory.

All UserIO Telegram operations must call this session owner over its existing
account-scoped API. Do not export session strings to other running clients or
start a second live client on the imported auth key; Telegram updates can be
stolen between clients. Stop any old Telethon/Pyrogram client before importing
its session. Library-specific adapters may remain available for standalone
consumers, but UserIO account operations share the connector-owned session.

## Constraints worth remembering

- Runtime check on 2026-10-21: the active connector was a child of
  `python -m universal_userio.container_runtime` using `/usr/local/bin/node`
  v22.23.3; the standalone `userio-telegram-ingress.service` was inactive.
  Recheck the actual process/supervisor before a future deployment; the old
  Node 12 compatibility note applied to a retired launch path.
- GramJS 2.26: `client.getPeerId(peer, true)` is **async** and returns the
  same marked id as `dialog.id` (`-100…` channels, `-…` groups, plain users).
  There is no `runUntilDisconnected`.
- Sharing a session auth key with another live client (one-shot scripts,
  other services) can steal the update stream — the ingest leg reconciles by
  polling precisely because of this. Never keep a second long-lived client on
  the same session.
- API credentials come from `age`-encrypted files under
  `/var/lib/universal-userio/telegram-qr/credentials/` (key:
  `/var/lib/universal-userio/secrets/telegram-qr.agekey`); env comes from
  `/etc/universal-userio.env` (`USERIO_API_TOKEN`, `USERIO_TELEGRAM_2FA_PASSWORD`).

Webpage-preview text handling mirrors
`megamen32/mcp-telegram@codex/read-webpage-preview-messages`
(`extractMessageText`): message text first, then the visible webpage
`title`/`description` when the body is empty.

## Native mirror contract

`message.out` and `message.date` are preserved as direction and provider Unix
time. Dialog inbox/outbox read maxima and live Raw read updates populate a
separate provider-read field; passive API/MCP history reads never send a Telegram read receipt. Human web viewing uses the opt-out read setting described below.
Outgoing, edited and historical messages never schedule agent delivery.

The existing reconciliation loop repairs recent history without notifying or
sending. A bearer-protected `POST /reconcile` with exact `account_id` and
`peer_id` performs one bounded200-message repair on the connected client. It
creates no new session or polling worker. Missing database IDs within the
returned history range are individually probed with getMessages(ids); only a
successful exact-ID absence or native deletion update creates a tombstone.
Message/event/draft/receipt identities remain retained. No inferred deletion
is made outside that range. Runtime Node budget224/256MiB (measured soft adjustment2026-10-09), CPU1, tasks64 and
existing20-dialog/5-minute reconciliation cadence are unchanged.

## Approved send attempt journal

The connector owns every Telegram session, so it is the only process that can
say whether an approved message reached the provider. `POST /send` accepts an
optional `attempt_id` (UserIO sends its draft id) and journals the attempt in
`/var/lib/universal-userio/telegram-qr/send-attempts.json`:

| state | meaning |
|---|---|
| `pending` | the attempt was recorded before the provider call and the answer never came back |
| `sent` | the provider accepted it; the journal keeps the provider message id |
| `refused` | the connector refused before any provider call, so nothing was submitted |
| `unknown` | the send failed in a way that may already be on the wire |

The journal stores ids and timestamps only, never a message body. It also makes
an approved send idempotent: a repeated attempt id returns the recorded receipt
without sending again, and an attempt in `pending` or `unknown` is never
replayed. The "may already be on the wire" answer is a `502` on purpose —
UserIO treats `4xx` as a refusal that releases the claim, and a release there
could duplicate a delivered message.

`POST /send-attempt` with an exact `attempt_id` is the read-only reconciliation
route. It answers `sent`, `refused`, `pending`, `unknown` or `absent`, plus the
journal epoch. It never sends anything. `absent` proves non-submission only for
an attempt claimed after the epoch; an older claim keeps its unknown outcome.

## Approved document upload

`GET /upload-limit?account_id=telegram:<id>` returns the selected session's
current MTProto file-part and caption ceilings from Telegram app configuration.
`POST /send-file` receives approved bytes as an octet stream and small base64url
metadata in `X-UserIO-File-Metadata`. It streams bytes to a private temporary
file, checks exact length and SHA-256, sends through the same session with
GramJS `sendFile` (using Telegram's media classification by filename unless
the action forces a document), and records the provider message ID in the
existing send-attempt journal. Unknown outcomes are never replayed. Temporary
files are removed after each request.

## Human web read receipts

Authenticated `POST /read` takes exact `account_id`, numeric `peer_id` and a positive
`max_id`; it uses the already connected account client and never falls back to a
different account. Official Telegram `messages.readHistory` / `channels.readHistory`
are selected from the actual input peer. No mentions-clearing call is added.
UserIO's normal conversation read endpoint validates owner/account/message provenance
and updates provider state using the native ID watermark only after acknowledgement.
Web viewing defaults to automatic reading; the persistent per-user “Режим скрытности”
setting disables it. API/MCP history fetching and background subscription remain
read-only. MAX/SMS/phone currently record reading locally in UserIO; no unsupported
external receipt is implied.

## Account-bound folder metadata

Protected `GET /folders?account_id=telegram:<id>&folder_ids=10,15` reads only the
selected existing connected account, verifies its actual identity and returns
folder title, marked include/pinned/excluded peer IDs, category flags and
mute/read/archive exclusions. It never sends, marks read, imports sessions or
starts another client. These are filter rules, not a guessed complete folder
membership; apply all flags and exclusions before changing UserIO chat policy.
Telegram Helper's older folder summary exposes only counts, which is insufficient
for this selection. Original source-first TL/Android/tweb/installed GramJS gate
and focused exact-account metadata checks are retained with the owning release.
`resolve=1` additionally batches only explicitly included/pinned, nonexcluded
InputPeers through the same client. It returns marked peer ID, name and kind,
without phone/access-hash/session values or message text. Category flags remain
separate; this option does not silently turn an automatic “all groups” filter
into a UserIO allow-all policy. Missing known chats can then use the existing
exact-account `/reconcile` history route; historical ingestion remains silent.

## Approved Telegram administration

The authenticated `/admin/prepare` route resolves exact user/peer IDs and
checks current group/channel type and creator rights without mutating Telegram.
`/admin/execute` is called only by UserIO after the immutable proposal hash is
explicitly approved. Its fsynced `admin-actions.jsonl` journal is keyed by the
UserIO action ID: a stored complete/partial result is returned again, while a
previous `sending`/unknown result is never submitted a second time. Group
membership changes use the basic-group methods or supergroup channel methods
according to the live Telegram entity; supergroup removal is a ban. Channel
deletion checks current creator ownership again immediately before deletion.


## Personal browser enrollment

NEW browser slots resolve the actual personal UserIO cookie through
`GET /v1/connection-principal`. `slot-owners.json` stores only slot→user identity
with mode0600; the cookie stays transient until registration and is never stored.
`/state` and code/password/start are limited to that user's slots. Existing slots
without metadata retain the deployment owner and their sessions are untouched.
New accounts register through that same user's cookie, with normal reply support;
failed registration does not start ingestion as the operator. Service ingress
uses the existing unique registered account owner and refuses ambiguous bindings.
Install `enrollment-owner.mjs` with `server.mjs` before the worker restart.
