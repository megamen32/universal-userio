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
{"request_id":"r","state":"connected","account_ref":"telegram:123","display_name":"Example","premium":true}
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
outage HTTP 200 returns the last connected state and account with `confirmed:
false`. Keep the binding; this is neither a fresh verification nor a loss.
The next read probes again. A definitive end returns `disconnected` with
`session_ended` and removes access.
