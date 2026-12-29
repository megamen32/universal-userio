# Telegram account consent v1

POST JSON to `/v1/account-links/{start,read,cancel,revoke}` with the product's
personal Bearer key. Only explicitly registered messenger keys qualify. Never
log authorization links. Store the request ID against the initiating customer;
check this binding and read the state server-side before granting access.

Start (placeholders; return URL must exactly match a registered HTTPS URL
without query or fragment):

```json
{"product_id":"opaque","idempotency_key":"attempt","return_url":"<registered URL>"}
```

Repeat with identical arguments to recover a lost start. Changed arguments
conflict (409). Read with `{"idempotency_key":"attempt"}` or, like cancel
and revoke, `{"request_id":"r"}`. Successful responses are HTTP 200:

```json
{"request_id":"r","state":"awaiting_person","expires_at":1900000000,"link":"<one-time UserIO URL>"}
{"request_id":"r","state":"connected","confirmed":true,"account_ref":"telegram:123","display_name":"Example","premium":true}
{"request_id":"r","state":"expired"}
{"request_id":"r","state":"cancelled"}
{"request_id":"r","state":"failed","reason":"account_in_use"}
{"request_id":"r","state":"disconnected","reason":"session_ended"}
```

Expiry is Unix seconds (ten minutes); link omitted after browser claim.
Premium may be null. Only UserIO handles QR and password. UserIO returns
to the registered URL with `?request_id=r` only. Poll read if return is lost.
Cancel pending requests; revoke connected grants. Revocation denies access
immediately (`disconnected`, reason `revoked` or `logout_pending` until
readback). Login failure uses `login_failed`. Reconnect only with a fresh
attempt and consent. Errors: 400 invalid arguments or return URL, 403 key
not enabled, 404 unknown or foreign request, 409 invalid transition, 503
temporarily unavailable (read before acting). Use existing messenger operations
with the same key and the returned account_ref. No purchase or charge.

A connected read includes `confirmed`: true only for an active probe. On an
outage HTTP 200 returns the last connected state and account with `confirmed: false`. Keep the binding; this is neither a fresh verification nor a loss.
The next read probes again. A definitive end returns `disconnected` with
`session_ended` and removes access.


## Product access

Register a personal `scoped_messenger` key for the product. Existing registered
`messenger_actions` keys can still start and revoke links. Consent names the
product and authorizes AI to read any needed chats (including groups), view
profiles and send as the person, including first messages to strangers within
product limits. The person can revoke on the claimed page or end the session
in Telegram under Devices. UserIO does not enforce the product's outreach quota.

For a scoped key, `userio.accounts.list` includes its own accounts and only
its connected links. Each link grants `read_write` for all chats on that one
account without changing any existing grant. Use its `account_ref` with
`userio.contacts.resolve`, `userio.messages.prepare`, `userio.messenger.resolve`
and `userio.messenger.account_read`. Send with `userio.messages.send` using the
prepared draft ID and the exact approval snapshot. Never replay an uncertain send.
Drafts, actions, uploads and events belong to the connected link, even when two
keys have the same owner. Revoking or ending it invalidates these handles.

Read `flags` before acting. Check `first_contact`, `profile`, `own_profile`,
`history_page`, `conversation`, `account_events`, `reconcile` and `search_groups`
individually. Use `userio.messenger.account_write` only when the connector
advertises `join_group`, `delete_own` or `forward` and confirm the action.
Unsupported operations are false. The session host connector sends text, also as an answer:
pass `reply_to` to `userio.messages.prepare`. It has no files, reactions or other
`userio.messenger.propose` actions. `set_profile` and
`set_showcase` are always false and denied, even if the connector supports them. Unknown tools receive no link authority.
