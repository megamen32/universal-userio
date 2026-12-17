# Known unrelated defects

## MCP Matrix snapshot/uncertain-send regressions (2026-11-26)

`tests/test_mcp_surface.py::test_matching_snapshot_claim_blocks_edit_and_duplicate_send`
fails with missing `sent`; both variants of `test_uncertain_delivery_keeps_claim_and_blocks_retry`
leave the draft `proposed` rather than `sending`. Reproduced unchanged against
committed HEAD, independently of the DION dirty integration, by extracting
`git archive HEAD src tests/test_mcp_surface.py pyproject.toml` into
`/tmp/opencode/dion-baseline-regression` and running its tests with that source
on `PYTHONPATH`. Found during DION HTTP/MCP regression checks (62 passed, 3 failed).
Not changed as part of DION work.

Also reproduced on baseline `a48592dd` and hotfix merge `25d3557c`.

## Telegram ingress of the owner account dead since 2026-11-29 09:31 MSK: sessions AUTH_KEY_DUPLICATED (2026-12-01)

Found 2026-12-01 16:15–16:45 MSK while checking whether UserIO can read the "Дмитрий Семерин"
dialog (`conv_292fe01e3ce846387a7d2417`, account `telegram:540308572`). Read-only; nothing changed.

**Symptom.** No Telegram message is stored after 2026-11-29 09:31 MSK in any of the 48 Telegram
chats of the account (newest `received_at`; the dialog itself ends at 2026-11-24 22:47). Every
`userio.channels.read` returns `sync: {status: failed, error: HTTPError, stale: true}`;
`userio.messenger.history` with `refresh: true` returns `provider_read_http_400` in 0.2 s.
The MCP endpoint itself answers (initialize, tools/list, accounts.list) when called directly.

**Bridge log** (`docker logs userio-backend`, release `f65d3d36`, container started 2026-12-01
15:08:06 MSK): two seconds after the first connect, `sync account-14 error: 406:
AUTH_KEY_DUPLICATED (caused by InvokeWithLayer)` and `sync account-14: saved session needs a
fresh login; no send can use it`; the same for accounts 6, 7, 8 and 9 (the other Telegram accounts
of `userio.accounts.list`), and `account-3: AUTH_KEY_UNREGISTERED`. Repeats every sync cycle
(5 times in 75 min). `account-10` in the same process is live. Same window: 286 `Error: TIMEOUT`
from the GramJS update loop and 140 `MAX reconnect after WebSocketAddressException`
(`[Errno -2] Name or service not known`; MAX host not identified).

**Checked, not the cause.** One GramJS client per session at start (7 for 7 files in
`/var/lib/universal-userio/telegram-qr/sessions/`). The second UserIO state copy
(`userio-airlock-standalone-move-userio-1`, started 2026-11-28 15:44 MSK) has an empty
`telegram-qr/sessions/`, so it does not share the keys. Root cause not established: Telegram
rejects the keys as used in two places; the second user is not found on server-100.

**Reproduce (read-only).** `userio.channels.read {channel: telegram, chat_id:
conv_292fe01e3ce846387a7d2417, history_limit: 3}` → `sync.status = failed`;
`docker logs --since 15m userio-backend 2>&1 | grep 'sync account-'`.

**Impact.** Reading and sending from these accounts are refused by the bridge. Recovery needs a
fresh QR login of each account by the owner; not done here.
