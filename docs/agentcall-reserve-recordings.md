# Записи телефонных звонков с резервного сервера44

`userio-agentcall-archive-ingress.service` на сервере100 автоматически читает
завершённые записи с44 через существующий SSH аккаунта `roomhacker`.
Нового аккаунта, ключа, звонка или распознавания этот процесс не создаёт.

После COMPLETE записи и штатной расшифровки процесс переносит обе WAV дорожки,
текст и timeline в существующий приватный архив AgentCall. Только после проверки
UUID, аккаунта, собеседника, формата WAV и атомарного появления папки публикует
сообщение «Звонок завершён» через обычный UserIO ingress. В истории пользователя
работают прежние два плеера, расшифровки под ними и авторизованное скачивание.

Сообщение имеет стабильный идентификатор по UUID звонка. Прерывание HTTP после
переноса файлов повторяет тот же приём сообщения; завершённые записи не
копируются повторно. Исходные записи44 сохраняются. Коллизия с чужой локальной
папкой не разрешается перезаписью. Незавершённые записи ждут следующего прохода.

Настройка сервиса: `USERIO_ARCHIVE_SSH_HOST=192.168.2.5`,
`USERIO_ARCHIVE_SOURCE_DIR=/var/lib/agentcall/recordings`,
`USERIO_ARCHIVE_RECORDING_HOST=server-44`,
`USERIO_ACCOUNT_ID=phone100`, прежний `/etc/universal-userio.env` для ingress.
Чтение SSH использует прежние known_hosts/ключи, без их копирования. На44 нет
нового демона или checkout; короткая read-only Python операция приходит на stdin.
Если записи лежат на том же узле, что и UserIO, вместо SSH задайте
`USERIO_ARCHIVE_LOCAL_DIR=/var/lib/agentcall/recordings` и смонтируйте каталог
read-only. В этом режиме источник не удаляется и не переименовывается. Запись
берётся только после `manifest.complete=true` и
`transcription-job.json` со статусом `COMPLETE`; последний маркер записывается
в `voice/agentcall_recording_transcribe.py` в `finish_job`, строкой
`job['status']=result['status']`.

Бюджет100: RAM128MiB/high и256MiB/max, swap0, CPU0.5,32tasks, IOWeight10.
Прежде установки real двухархивный проход занял1.85s, peakRSS21.1MiB.
Один перенос ограничен120s/512MiB, JSON2MiB, до4096 папок источника,
до8 новых архивов за проход; интервал15s. Дополнительный архив ограничен5GiB
и сохраняет20GiB свободного диска; превышение откладывает перенос, без удаления.
Temporary staging ограничен одним архивом. Checkpoint содержит до10000 UUID.

Проверки: fast unit — отказ inbox после атомарного переноса/возобновление без
копий, неверный WAV, частичный tar и сохранение чужой папки; expected2s/max20s.
Focused integration — реальные completed44 архивы, обе дорожки/расшифровки,
повторный проход0new; expected3s/max30s. Source proof сам по себе не заменяет
проверку авторизованной истории и воспроизведения в установленном UserIO.

## Explicit repair of historical imported Matrix call recordings

The old archive importer copied independently-owned native recordings without
creating a local Matrix history message. Do not republish them through the
phone ingress token. After the reviewed code is installed, the operator may
repair an explicitly chosen list of completed incoming Matrix call UUIDs from
the canonical archive, including recordings older than the import checkpoint.
No archive discovery or startup backfill is added; this command never imports a file, contacts Matrix, or answers a call.

Use the exact existing UserIO SQLite database and archive directory. Run the
read-only check first:

```sh
python -m universal_userio.matrix_archive_history \
  --database "$USERIO_DATABASE_PATH" \
  --archive "$USERIO_ARCHIVE_ROOT" \
  --call-id "$REVIEWED_CALL_UUID"
```

Repeat `--call-id` for up to 100 distinct explicitly selected UUIDs. Dry-run
opens SQLite in read-only mode, verifies the closed archive and existing
account/room association, and reports the content fingerprint and
`ready_for_apply_policy_check` where the writer's authorization check remains. It does not change the checkpoint
or any archive. Run both phases with the same `USERIO_CORE_READ_VALIDATION`
mode as the installed backend; the command selects it once at startup and
refuses a missing or failed native core rather than falling back. With the ordinary operator's authorization for this exact
selection, add `--apply` to perform a bounded repair. The writer captures
every archive member hash and revalidates the same evidence within its own SQLite transaction, checks the existing route
permission, and writes a neutral **Запись входящего звонка Matrix** event and
exact account/room/user/archive binding together. It retains both original
recording timestamps in the receipt and places the event at the source start
time. Existing chat participant and ordering are not replaced by repair time.

A previous existing event (including tombstones), ambiguous tenant, missing
canonical room, changed file, or incomplete archive is deliberately skipped.
The checkpoint is not required (the old flag remains accepted). Do not fabricate
the missing association. Playback for a new archive event requires the
durable binding and matching manifest/transcript hashes; no answer or call-ended message
is inferred from a completed recording. Retry is idempotent. Select older
call receipts only: modern receipt projection already writes its own true
answer event on verified admission.
