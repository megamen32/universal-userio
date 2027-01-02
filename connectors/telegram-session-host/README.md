# Telegram through the session host

One process per trusted UserIO account binding; people's own accounts share one more
process, see [Linked accounts](#linked-accounts). No Telegram session, Python SDK,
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

### Операции аккаунта

`userio.messenger.account_read` и `userio.messenger.account_write` требуют доступа ко всему аккаунту. `flags` показывает доступные возможности. `peer_ref` — строка с подписанным номером чата. Для вступления передайте тот же запрос и лимит поиска: членство проверяется повторным поиском. Если группа пропала из выдачи, результат неизвестен. Профиль ограничен полями `get_entity`.

Хост не сообщает устройство автора: `unattributed` означает своё сообщение без подтверждённой связи с отправкой коннектора. Прочтение — граница `through`, история после разрыва читается отдельно. Лента хранится в базе CLAIMS с момента обновления. Сохраняйте эту базу при перезапусках.

Хост не умеет атомарно переслать оригинал с дополнительным текстом. Ссылка `original` состоит из `peer_ref` и `message_ref`; сначала идёт пересылка с автором, затем текст ответом на неё. При ошибке вторая часть может отсутствовать. Не повторяйте неопределённую операцию. Хост не гарантирует приём заявки в закрытую группу и не возвращает список удалённых сообщений: коннектор проверяет отсутствие сообщения отдельно.

`own_profile` возвращает имя, описание, юзернейм, последнее фото аккаунта и пределы длины. `set_profile` меняет имя, описание и фото или убирает фото по `photo_ref`. Имя передаётся целиком в `display_name`. У каждой части свой ключ: повтор с тем же `request_id` доделывает недостающее и не загружает фото второй раз. Прежние фото остаются в профиле, поэтому удаление нового возвращает прежнее.

`own_showcase` возвращает дату рождения, сториз и музыку профиля. `set_showcase` делает ровно одно изменение за запрос: `birthday`, `story`, `music` или снимает их через `remove_birthday`, `remove_story_ref`, `remove_music_ref`. Сториз видят все 24 часа, с `keep` она остаётся в профиле. Файл до 10 МиБ. Повтор с тем же `request_id` не публикует второй раз. Пока файл уходит в Telegram, лента и сообщения аккаунта не ждут.

## Broker-assigned accounts (opt-in)

Leave `BROKER_CONSUMER` unset to keep the existing single-account configuration
and the existing `CLAIMS` database. To add discovery, set `BROKER_CONSUMER`,
`BROKER_URL`, `BROKER_TOKEN_FILE` (read access to the broker assignment list)
and `USERIO_REGISTRATION_TOKEN_FILE`. Keep `HOST_URL`, `HOST_TOKEN_FILE`,
`USERIO_URL`, `PORT` and `CLAIMS`. The host credential must be for the same
broker consumer and the host must admit broker-assigned accounts for it. To
run only broker accounts, omit both `HOST_ACCOUNT` and `ACCOUNT_REF`; to keep
a pinned account alongside discovery, leave all of its existing settings in
place. The separate consent-link process is unchanged.

UserIO's `USERIO_BROKER_REGISTRATIONS` is a JSON object keyed by broker
consumer. Each value has `token_id` (the ID of an existing `scoped_messenger`
personal key, not its bearer value), `secret` (a dedicated connector
registration credential matching the file above), and `connector_url` (the
connector base URL as reached from UserIO). Use a different secret per consumer
and never reuse a service, session host, broker, consent-link or personal
credential. Supply these values through the deployment's secret management.
With no mapping, UserIO does not accept registrations. Enabling one mapping
lets that connector make its assigned accounts visible and readable/writable
by **that one key only**, without granting the connector UserIO service or
personal-key access. The connector is trusted to verify the broker assignment
and account identity before registering it. Registrations are renewed while
serving an assignment and expire after 15 minutes without renewal. A confirmed
removal hides the account immediately. Registration expiry or removal does not
delete stored history or make an account available for another key to claim.

Use one connector process per consumer with a persistent local `CLAIMS` file
and directory. Keep the same database and adjacent reader-lock files. Locks
exclude another process sharing this path; a copied database or a replica
with separate storage does not provide reader exclusion. Keep the same
session host executor identity: upstream event acknowledgments are scoped to
consumer, executor and account; local feed entries, gaps and send claims are
scoped to the account in the retained database.

Roll out UserIO's code and configuration first (restart UserIO to activate
the code/configuration). Confirm the session host already allows the consumer's
broker assignments, then update and restart just this connector with the
retained claims volume. Subsequent assignment changes do not require a
restart. To undo, disable the UserIO mapping, restart UserIO with that setting
removed, and restart the connector with discovery disabled or with its prior
image/configuration. Do not remove the claims database or reissue pending sends.
