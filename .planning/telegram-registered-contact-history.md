# Migrate the existing username contact-history consumer to native resolver

Actual source path before: contact_check._username_conversation calls
api._provider(account).resolve_username; unregistered TelegramMirrorProvider
implements this via Node POST /resolve. For a registered Telegram account,
api._provider instead returns MessengerConnector (no resolve_username).
The method failure is caught as unresolved identity, so registered native
accounts never reach contact.resolve or history.refresh for has_contacted
by username. This is an existing consumer migration gap, not an invented
new operation or a claim of live traffic.

Native replacement already exists: contact_resolve.rs and server.rs
contact.resolve use contacts.ResolveUsername in the already verified,
account-owned Rust session, cache the exact access hash internally and return
peer_id/name/username. Registered contact_start already uses it. Reuse that
same existing HTTP contract and capability in MessengerConnector.resolve_username
for contact_check. No Rust rewrite, new capability flag, or provider-specific
HTTP endpoint. The existing account-wide identity/history caller grant,
enabled account read permission, user read permission and unique registration
are required. Result username must match case-insensitively; a positive native
peer ID is required, and any echoed account identity must match. The already
scoped registry supplies account provenance if the native result omits it.
The existing local conversation projection and registered history.refresh
then work without a Node resolver, provider chat creation, contact import,
read acknowledgement or send.

Typed legacy Node native errors carry specific code and rate-limit delay.
Current Rust contact.resolve exposes ordinary v1 errors only; generic not_found
also covers missing/mismatched native entity and non-user target, so it is not
proof of USERNAME_NOT_OCCUPIED. Registered generic failure maps to the existing
identity unavailable receipt (UNKNOWN, no invented provider code or wait).
Account scope refusal is a permission error. Partial/empty registered history
does not establish NOT_CONTACTED: existing positive outgoing evidence still
proves CONTACTED. Full native negative history scan certificate and typed
native identity errors remain distinct parity gates.

Actual verification: initial 5-test synthetic registered consumer suite
failed four expected cases (no contact.resolve dispatch, positive evidence
not reached, no typed unavailable, no receipt validation). After the minimal
adapter method, 7/7 tests pass using actual Messenger, Store and registry with
synthetic native responses: exact username then native history dispatch,
outgoing CONTACTED, empty UNKNOWN, mismatched result no local conversation,
generic not_found remains UNKNOWN, phone/untyped input rejected before
dispatch, missing/ambiguous registration and revoked read no fallback.
Existing typing fixture 3/3 and Node username reference tests 2/2 passed.
No real calls, account data or deployment. No Rust source change/build.

Cutover: for registered accounts, no separate legacy resolver call remains
in this contact history consumer; existing registration controls selection.
For unregistered accounts the legacy Node /resolve stays as before. Its
REMOVE_AFTER 2027-02-14 depends on username AND phone parity, with phone
branch ImportContacts an actual mutation; do not remove it based on this
read-only username migration. Native typed error and full history-evidence
parity should be verified before retiring the corresponding legacy
username/history behavior. Existing deployment, account ownership and
legacy fallback rules unchanged. No new removal date or rollout.
