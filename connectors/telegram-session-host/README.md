# Telegram through the session host

One process per trusted UserIO account binding; people's own accounts share one more
process, see [Linked accounts](#linked-accounts), and so do the accounts the broker assigned,
see [Assigned accounts](#assigned-accounts). No Telegram session, Python SDK,
handshake, or provider connection. Register the loopback listener (`PORT`) with
`CONNECTOR_TOKEN_FILE` for discovery and execute. Set `ACCOUNT_REF` to the UserIO
account and `HOST_ACCOUNT` to the corresponding broker account id. Configure
`HOST_URL` (origin), `HOST_TOKEN_FILE` (operation:execute), `USERIO_URL` (origin)
and a distinct `INBOUND_TOKEN_FILE` registered in `USERIO_INBOUND_CONNECTORS`.
Use private files and a persistent, account-specific SQLite path `CLAIMS` for
draft keys, intent digests and sent ids. Keep the same consumer and executor.
Never run a second reader on this binding. See the [v1 contract](../../docs/connector-contract-v1.md).

Approved text draft `reply` is advertised with `rpc` and `send_message`. With `send_file` on
the host `media_send` and `media_inline` are advertised too: one file of at most 16 MiB with a
caption. The bytes are checked and staged on the host before the draft is claimed.
`formatting` is advertised when the host grant lists `formatting_entities`: draft and
forward `entities` (UTF-16 offsets) then go out as explicit host entities. A span that does
not fit the text, or an older host, sends the same plain text.
Numeric reply anchors require `get_messages` and an exact text match. Unsupported:
albums, threaded sends, group search and public unbounded history reads.
The passive stream requires `events` and `events.subscribe`. The host owns the
cursor. Pending sends are reconciled by key only; unresolved outgoing events
remain unattributed. A missing receipt never authorizes another send.

The older host lacks group search and history without explicit ids. The newer
Rust HTTP contract documents native `get_messages` pages (`limit`, `offset_id`);
only gap repair uses these pages for known peers. No Telegram fallback. A gap
cannot establish history for unknown chats. No media download is attempted.

A refused operation answers `unknown`, as before. When the refusal holds back the
whole account, its reason is kept in the CLAIMS store and `account_events` returns
the newest 20 under `restrictions`; the shape is in `docs/connector-contract-v1.md`.
Refusals before this version, and restrictions met by other clients, are not known.

`deploy/k3s.yaml` runs the connector next to the host when UserIO is on another
node. The release binary is an artifact of the CI run on `main`.

## Linked accounts

With `LINK_SECRET_FILE` set the same binary serves, in one process, every account that a
person connected on the consent page, and the page itself at `/account-link/`. It refuses
to start together with `ACCOUNT_REF` or `HOST_ACCOUNT`: the accounts of the operator keep
their own processes. The [product contract](../../docs/contracts/own-account-link.md) is UserIO's.

| Setting | Value |
| --- | --- |
| `PORT`, `HOST_URL`, `HOST_TOKEN_FILE`, `USERIO_URL` | as above; the host token must be of the consumer that `tsh-login` connects accounts for |
| `CLAIMS` | a private persistent **directory**; each link has a file in it, deleted after the link ends |
| `LINK_SECRET_FILE` | the same value as `USERIO_LINK_SECRET` of UserIO |
| `LINK_ORIGIN` | the public origin of the page, the same as `USERIO_LINK_ORIGIN` |
| `LOGIN_URL`, `LOGIN_TOKEN_FILE` | origin and token of the login service `tsh-login` |

UserIO itself needs four settings. Without `USERIO_LINK_SECRET` or `USERIO_LINK_ORIGIN` every link call
is refused; without a product in `USERIO_LINK_KEYS` that product cannot start a link.

| UserIO setting | Value |
| --- | --- |
| `USERIO_LINK_SECRET` | shared with this process, see `LINK_SECRET_FILE` |
| `USERIO_LINK_ORIGIN` | the public `https://` origin of the page |
| `USERIO_LINK_CONNECTOR_URL` | the address of this process inside the cluster |
| `USERIO_LINK_KEYS` | JSON, the products that may ask for accounts: `{"<id of the product's API key>": {"name": "shown to the person", "returns": ["https://exact return address"]}}` |

UserIO reaches this process at `USERIO_LINK_CONNECTOR_URL`. Publish only the page; `/links/`
and UserIO's `/v1/account-links/internal/` are for these two processes alone:

```nginx
location ^~ /account-link/ { proxy_pass http://LINKS_CONNECTOR; proxy_read_timeout 30s; client_max_body_size 8k; }
location ^~ /v1/account-links/internal/ { return 404; }
```

Every two seconds, and right after a login, the process asks UserIO for the connected links.
An account comes and goes without a restart and has a reader, a cursor, a store and two tokens
of its own; its connector address is `/links/<request id>`. When UserIO does not answer, the
accounts go on as they are. A login is named by its link in the login service, so a restart
loses neither a link nor a person in the middle of a login. One who signs in after the link
was cancelled or expired is logged out, and an unconfirmed logout is repeated until Telegram
confirms it. The QR text and the password pass through memory only.

`set_profile` and `set_showcase` are never offered for a linked account. `first_contact` needs both sending and
`get_entity`: a stranger is resolved by username, or was seen in a group, before the first message.

`deploy/links.yaml` runs it next to the session host. Run one such process. Offline CI: build with `cargo build`, then run `cargo test`,
`node --test page.test.mjs` and `python -m pytest -q .` with UserIO installed. Only synthetic loopback servers and temporary stores are used.

## Assigned accounts

With `BROKER_CONSUMER` set the same binary serves, in one process, every Telegram account the
account broker assigned to that consumer (`accounts.consumer` of the broker). It refuses to start
together with `ACCOUNT_REF`, `HOST_ACCOUNT` or `LINK_SECRET_FILE`: the operator's own accounts and
people's links keep their own processes and settings. Nothing is done per account by hand: the
broker's order going `preparing` → `ready` is the whole step.

| Setting | Value |
| --- | --- |
| `PORT`, `HOST_URL`, `HOST_TOKEN_FILE`, `USERIO_URL` | as above; the host token must be of a consumer that the session host admits for these accounts (`TG_SESSION_HOST_ASSIGNED_CONSUMERS`, or the allowlist file) |
| `CLAIMS` | a private persistent **directory**: one file per account with its claims, feed and drafts, and `index.sqlite` with the claims that keep two processes off one account |
| `BROKER_URL`, `BROKER_TOKEN_FILE`, `BROKER_CONSUMER` | the broker's origin, a token allowed `GET /v1/accounts`, and the consumer whose accounts this process serves |
| `ASSIGNED_SECRET_FILE` | the same value as `USERIO_ASSIGNED_SECRET` of UserIO |

UserIO needs three settings. **Without `USERIO_ASSIGNED_KEYS` no key gets an assigned account**: the
right is given key by key, and is off by default.

| UserIO setting | Value |
| --- | --- |
| `USERIO_ASSIGNED_SECRET` | shared with this process, see `ASSIGNED_SECRET_FILE` |
| `USERIO_ASSIGNED_CONNECTOR_URL` | the address of this process inside the cluster |
| `USERIO_ASSIGNED_KEYS` | JSON, which API key stands for which consumer: `{"<id of the API key>": {"consumer": "autogram"}}` |

Every five seconds the process reads `GET /v1/accounts?platform=telegram&status=active&consumer=<BROKER_CONSUMER>`
and asks the host who each account is that it does not serve yet (`get_me`, under a grant that goes
back at once). UserIO registers the account under a profile of its own and answers two credentials
per account, derived from the shared secret; its connector address is `/assigned/<broker account id>`.
Only a key named in `USERIO_ASSIGNED_KEYS` for that consumer sees it; another key has no way to it.
An account that is somebody's at UserIO (the owner's own, or a person's link) is refused and asked
again later: in five seconds, doubling, at most a minute. An account comes and goes without a
restart and has a reader, a cursor, a store and two tokens of its own; when the broker or UserIO
does not answer, the accounts go on as they are. The claims in `CLAIMS` keep two processes from
reading one account. `set_profile` and `set_showcase` are never offered for an assigned account,
as for a linked one.

`deploy/assigned.yaml` runs it next to the session host. Run one such process per consumer. Publish
nothing of it: `/assigned/` and UserIO's `/v1/assigned-accounts/internal/` are for these two
processes alone.

### Операции аккаунта

`userio.messenger.account_read` и `userio.messenger.account_write` требуют доступа ко всему аккаунту. `flags` показывает доступные возможности. `peer_ref` — строка с подписанным номером чата. Для вступления передайте тот же запрос и лимит поиска: членство проверяется повторным поиском. Если группа пропала из выдачи, результат неизвестен. Профиль ограничен полями `get_entity`.

Хост не сообщает устройство автора: `unattributed` означает своё сообщение без подтверждённой связи с отправкой коннектора. Прочтение — граница `through`, история после разрыва читается отдельно. Лента хранится в базе CLAIMS с момента обновления. Сохраняйте эту базу при перезапусках.

Хост не умеет атомарно переслать оригинал с дополнительным текстом. Ссылка `original` состоит из `peer_ref` и `message_ref`; сначала идёт пересылка с автором, затем текст ответом на неё. При ошибке вторая часть может отсутствовать. Не повторяйте неопределённую операцию. Хост не гарантирует приём заявки в закрытую группу и не возвращает список удалённых сообщений: коннектор проверяет отсутствие сообщения отдельно.

`own_profile` возвращает имя, описание, юзернейм, последнее фото аккаунта и пределы длины. `set_profile` меняет имя, описание и фото или убирает фото по `photo_ref`. Имя передаётся целиком в `display_name`. У каждой части свой ключ: повтор с тем же `request_id` доделывает недостающее и не загружает фото второй раз. Прежние фото остаются в профиле, поэтому удаление нового возвращает прежнее.

`own_showcase` возвращает дату рождения, сториз и музыку профиля. `set_showcase` делает ровно одно изменение за запрос: `birthday`, `story`, `music` или снимает их через `remove_birthday`, `remove_story_ref`, `remove_music_ref`. Сториз видят все 24 часа, с `keep` она остаётся в профиле. Файл до 10 МиБ. Повтор с тем же `request_id` не публикует второй раз. Пока файл уходит в Telegram, лента и сообщения аккаунта не ждут.
