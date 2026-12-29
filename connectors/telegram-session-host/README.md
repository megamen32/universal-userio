# Telegram through the session host

One process per trusted UserIO account binding. No Telegram session, Python SDK,
handshake, or provider connection. Register the loopback listener (`PORT`) with
`CONNECTOR_TOKEN_FILE` for discovery and execute. Set `ACCOUNT_REF` to the UserIO
account and `HOST_ACCOUNT` to the corresponding broker account id. Configure
`HOST_URL` (origin), `HOST_TOKEN_FILE` (operation:execute), `USERIO_URL` (origin)
and a distinct `INBOUND_TOKEN_FILE` registered in `USERIO_INBOUND_CONNECTORS`.
Use private files and a persistent, account-specific SQLite path `CLAIMS` for
draft keys, intent digests and sent ids. Keep the same consumer and executor.
Never run a second reader on this binding. See the [v1 contract](../../docs/connector-contract-v1.md).

Only approved text draft `reply` is advertised with `rpc` and `send_message`.
`formatting` is advertised when the host grant lists `formatting_entities`: draft and
forward `entities` (UTF-16 offsets) then go out as explicit host entities. A span that does
not fit the text, or an older host, sends the same plain text.
Numeric reply anchors require `get_messages` and an exact text match. Unsupported:
attachments, threaded sends, group search and public unbounded history reads.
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

Offline CI: build with `cargo build`, then run `python -m pytest -q test_offline.py`
with UserIO installed. Only synthetic loopback servers and temporary stores are used.

### Операции аккаунта

`userio.messenger.account_read` и `userio.messenger.account_write` требуют доступа ко всему аккаунту. `flags` показывает доступные возможности. `peer_ref` — строка с подписанным номером чата. Для вступления передайте тот же запрос и лимит поиска: членство проверяется повторным поиском. Если группа пропала из выдачи, результат неизвестен. Профиль ограничен полями `get_entity`.

Хост не сообщает устройство автора: `unattributed` означает своё сообщение без подтверждённой связи с отправкой коннектора. Прочтение — граница `through`, история после разрыва читается отдельно. Лента хранится в базе CLAIMS с момента обновления. Сохраняйте эту базу при перезапусках.

Хост не умеет атомарно переслать оригинал с дополнительным текстом. Ссылка `original` состоит из `peer_ref` и `message_ref`; сначала идёт пересылка с автором, затем текст ответом на неё. При ошибке вторая часть может отсутствовать. Не повторяйте неопределённую операцию. Хост не гарантирует приём заявки в закрытую группу и не возвращает список удалённых сообщений: коннектор проверяет отсутствие сообщения отдельно.

`own_profile` возвращает имя, описание, юзернейм, последнее фото аккаунта и пределы длины. `set_profile` меняет имя, описание и фото или убирает фото по `photo_ref`. Имя передаётся целиком в `display_name`. У каждой части свой ключ: повтор с тем же `request_id` доделывает недостающее и не загружает фото второй раз. Прежние фото остаются в профиле, поэтому удаление нового возвращает прежнее.
