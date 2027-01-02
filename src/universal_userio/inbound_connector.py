"""Account-bound passive ingress using a separately configured local secret."""
import base64
from collections import deque
import hmac
import json
import logging
import math
import os
import re
import stat
import threading
import time
from dataclasses import replace
from pathlib import Path

from .adapters import inbox_message_from_envelope
from .channels.telegram_media import session_event_attachments
from .contact_keys import peer_conversation_key
from .rust_core_binding import CoreBindingError, evaluate_result, store_read_evaluator


def outbound_credential_in_use(secret, connector_registry):
    """Existing distinct-credential policy, including rotated token files."""
    for connectors in connector_registry.registrations.values():
        for connector in connectors:
            outbound = getattr(connector, '_token', None)
            token_file = getattr(connector, '_token_file', None)
            if token_file:
                try:
                    outbound = Path(token_file).read_text().strip()
                except (OSError, UnicodeError):
                    raise ValueError('outbound credential unavailable') from None
            if outbound == secret:
                return True
    return False


def registrations(raw, service_token, connector_registry, store):
    entries = json.loads(raw)
    from .agentcall_archive_wire import valid_registration
    def valid_entry(entry):
        return valid_registration(entry) or (isinstance(entry, dict)
            and set(entry) == {'user_id', 'account_ref', 'token_file'}
            and all(isinstance(value, str) and value for value in entry.values()))
    if not isinstance(entries, list) or not all(valid_entry(entry) for entry in entries):
        raise ValueError('invalid inbound connector configuration')
    secrets = []
    for entry in entries:
        try:
            secret = Path(entry['token_file']).read_text().strip()
        except (OSError, UnicodeError):
            raise ValueError('inbound credential unavailable') from None
        if (not secret or not secret.isascii() or any(c.isspace() for c in secret) or secret == service_token
                or secret in secrets or store.authenticate_token(secret) is not None):
            raise ValueError('inbound credential conflicts with another credential')
        if outbound_credential_in_use(secret, connector_registry):
            raise ValueError('inbound credential conflicts with another credential')
        secrets.append(secret)
    return entries


def authenticate(entries, header):
    if not isinstance(header, str) or not header.isascii():
        return []
    matches = []
    for entry in entries:
        try:
            secret = Path(entry['token_file']).read_text().strip()
        except (OSError, UnicodeError):
            continue
        if secret and secret.isascii() and not any(c.isspace() for c in secret) and hmac.compare_digest(header, 'Bearer ' + secret):
            matches.append(entry)
    return matches


def _superseded_native_delivery(prior, message, original_at):
    # The bound connector must provide the exact original native timestamp.
    # An arrival time fallback cannot prove that a mismatching body is stale.
    edit = prior.get('edited_at')
    if (type(original_at) not in (int, float) or original_at <= 0
            or prior['received_at'] != original_at or prior['direction'] != message.direction
            or edit is None):
        return False
    return edit > max(original_at, message.edited_at or 0)


class VoiceRetryQueue:
    """Durable, deduplicated retries with background execution and bounded backoff."""

    def __init__(self, store=None, work_factory=None, *, retry_delay=5.0,
                 max_attempts=5, start_worker=False):
        self._store = store
        self._work_factory = work_factory
        self._retry_delay = retry_delay
        self._max_attempts = max_attempts
        self._items = {}
        self._lock = threading.Condition()
        self._execution_lock = threading.Lock()
        self._database_claim_path = None
        self._claim_warning_at = None
        self._stop = threading.Event()
        self._worker = None
        if store is not None:
            with store._lock:
                # The queue is single-consumer both within a store and across
                # independently opened connections to the same persistent DB.
                # A separate stable lock file avoids holding SQLite's writer
                # lock during transcription; the OS releases it on process exit.
                database = next(row[2] for row in store._connection.execute(
                    "PRAGMA database_list") if row[1] == "main")
                if database:
                    path = Path(database).resolve()
                    self._database_claim_path = path.with_name(path.name + ".voice-retry.lock")
                if not hasattr(store, "_voice_retry_execution_lock"):
                    store._voice_retry_execution_lock = threading.Lock()
                self._execution_lock = store._voice_retry_execution_lock
                with store._connection:
                    store._connection.execute("""CREATE TABLE IF NOT EXISTS voice_transcription_retries(
                        retry_key TEXT PRIMARY KEY, entry_json TEXT NOT NULL,
                        payload_json TEXT NOT NULL, next_attempt REAL NOT NULL,
                        attempts INTEGER NOT NULL DEFAULT 0)""")
                    columns = {row[1] for row in store._connection.execute(
                        "PRAGMA table_info(voice_transcription_retries)")}
                    if "attempts" not in columns:
                        store._connection.execute(
                            "ALTER TABLE voice_transcription_retries ADD COLUMN attempts INTEGER NOT NULL DEFAULT 0")
        if start_worker:
            self.start_background()

    def start_background(self):
        with self._lock:
            if self._worker is None or not self._worker.is_alive():
                self._stop.clear()
                self._worker = threading.Thread(
                    target=self._run, name="userio-voice-retry", daemon=True)
                self._worker.start()
        return self

    def close(self):
        self._stop.set()
        if self._worker is not None:
            self._worker.join(timeout=2)

    @property
    def pending(self):
        if self._store is not None:
            with self._store._lock:
                return self._store._connection.execute(
                    "SELECT COUNT(*) FROM voice_transcription_retries").fetchone()[0]
        with self._lock:
            return len(self._items)

    def add(self, key, work, record=None):
        if self._store is not None:
            if record is None:
                raise ValueError("durable voice retry requires a record")
            with self._store._lock:
                with self._store._connection:
                    inserted = self._store._connection.execute(
                        """INSERT OR IGNORE INTO voice_transcription_retries
                           VALUES(?,?,?,?,?)""",
                        (key, json.dumps(record["entry"]), json.dumps(record["payload"]),
                         time.time(), 0)).rowcount
            return bool(inserted)
        with self._lock:
            if key in self._items:
                return False
            self._items[key] = {"work": work, "attempts": 0, "next_at": 0.0}
            self._lock.notify_all()
            return True

    def retry_once(self):
        if not self._execution_lock.acquire(blocking=False):
            return False
        try:
            if self._database_claim_path is not None:
                return self._retry_shared_database_once()
            return self._retry_claimed_once()
        finally:
            self._execution_lock.release()

    def _retry_shared_database_once(self):
        # Avoid touching the sidecar on idle ticks. This is only a hint: the
        # actual row is selected again under the cross-process claim.
        with self._store._lock:
            due = self._store._connection.execute(
                "SELECT 1 FROM voice_transcription_retries WHERE next_attempt <= ? LIMIT 1",
                (time.time(),),
            ).fetchone()
        if due is None:
            return False
        fd = self._acquire_database_claim()
        if fd is None:
            return False
        try:
            # Keep ownership through the existing effect and durable
            # delete/backoff. Never unlink the shared lock inode.
            return self._retry_claimed_once()
        finally:
            self._close_database_claim(fd)

    def _claim_unavailable(self):
        now = time.monotonic()
        if self._claim_warning_at is None or now - self._claim_warning_at >= 60:
            # Do not log filenames or OS exception text (which may contain them).
            logging.getLogger(__name__).warning("voice retry claim unavailable; unlocked processing disabled")
            self._claim_warning_at = now

    def _close_database_claim(self, fd):
        try:
            os.close(fd)
        except OSError:
            self._claim_unavailable()

    def _acquire_database_claim(self):
        fd = None
        acquired = False
        try:
            import fcntl
            # Platforms without a safe file claim must fail closed, not run
            # an unlocked provider. The background loop already waits on False.
            if not hasattr(os, "O_NOFOLLOW") or not hasattr(fcntl, "flock"):
                raise OSError("safe claim unavailable")
            fd = os.open(self._database_claim_path, os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600)
            if not stat.S_ISREG(os.fstat(fd).st_mode):
                raise OSError("voice retry database claim is not a regular file")
            try:
                fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                return None
            acquired = True
            return fd
        except (ImportError, OSError):
            self._claim_unavailable()
            return None
        finally:
            if fd is not None and not acquired:
                self._close_database_claim(fd)

    def _retry_claimed_once(self):
        if self._store is None:
            with self._lock:
                due = [item for item in self._items.items() if item[1]["next_at"] <= time.monotonic()]
                if not due:
                    return False
                key, item = due[0]
            try:
                succeeded = bool(item["work"]())
            except Exception:
                succeeded = False
            with self._lock:
                if succeeded or item["attempts"] + 1 >= self._max_attempts:
                    self._items.pop(key, None)
                else:
                    item["attempts"] += 1
                    item["next_at"] = time.monotonic() + self._retry_delay * (2 ** (item["attempts"] - 1))
            return succeeded

        with self._store._lock:
            row = self._store._connection.execute(
                """SELECT retry_key,entry_json,payload_json,attempts
                   FROM voice_transcription_retries
                   WHERE next_attempt <= ? ORDER BY next_attempt LIMIT 1""",
                (time.time(),)).fetchone()
        if row is None:
            return False
        key, entry_json, payload_json, attempts = row
        record = {"entry": json.loads(entry_json), "payload": json.loads(payload_json)}
        try:
            succeeded = bool(self._work_factory(record))
        except Exception:
            succeeded = False
        with self._store._lock:
            with self._store._connection:
                if succeeded or attempts + 1 >= self._max_attempts:
                    self._store._connection.execute(
                        "DELETE FROM voice_transcription_retries WHERE retry_key=?", (key,))
                else:
                    self._store._connection.execute(
                        """UPDATE voice_transcription_retries
                           SET next_attempt=?, attempts=? WHERE retry_key=?""",
                        (time.time() + self._retry_delay * (2 ** attempts), attempts + 1, key))
        return succeeded

    def _run(self):
        while not self._stop.is_set():
            if not self.retry_once():
                self._stop.wait(0.25)



def _retry_voice_record(service, record):
    entry, original = record["entry"], record["payload"]
    refreshed, failed = _prepare_voice_event(service, entry, original)
    if failed is not None:
        return False
    with service._store._lock:
        _event(service, entry, refreshed, time.time())
    return True


def _voice_retry_queue(service):
    with service._store._lock:
        queue = getattr(service, 'voice_retry_queue', None)
        if queue is None:
            # Seven retries at an exponential 30-second delay span more than an hour.
            queue = VoiceRetryQueue(
                service._store, lambda record: _retry_voice_record(service, record),
                retry_delay=30.0, max_attempts=8)
            service.voice_retry_queue = queue
    return queue


def _prepare_voice_event(service, entry, payload):
    if not isinstance(payload, dict) or set(payload) != {'route_id', 'account_id', 'event'}:
        return payload, None
    event = payload.get('event')
    message = event.get('message') if isinstance(event, dict) else None
    media = message.get('media') if isinstance(message, dict) else None
    if (not isinstance(message, dict) or message.get('outgoing')
            or not isinstance(media, dict) or media.get('kind') != 'voice'):
        return payload, None
    registry = getattr(service, 'connector_registry', None)
    connector = None
    if registry is not None:
        try:
            connector = registry.select(entry['user_id'], entry['account_ref'], 'download')
        except Exception:
            connector = None

    def download(handle):
        if registry is None or connector is None:
            raise RuntimeError('voice download connector unavailable')
        response = registry.execute(entry['user_id'], entry['account_ref'], 'download',
                                    {'media_handle': handle}, connector=connector)
        return response.get('content', response)

    from .messenger_max_media import transcribe
    enriched = enrich_voice_message(message, download=download, transcribe=transcribe)
    prepared = dict(payload, event=dict(event, message=enriched))
    return prepared, message if enriched.get('body') == '[Voice message]' else None



def _voice_placeholder_event(payload):
    event = payload["event"]
    message = event["message"]
    media = message["media"]
    placeholder = dict(message, body="[Voice message]", attachments=[{
        "kind": "voice",
        "content_type": str(media.get("mime_type") or media.get("content_type") or "audio/ogg"),
        "provider_ref": media["media_handle"],
        "transcription_status": "retryable",
    }])
    return dict(payload, event=dict(event, message=placeholder))

def ingest(service, entry, payload, now):
    # Admit voice immediately. Download and Whisper run only in the retry worker.
    is_voice = (isinstance(payload, dict) and set(payload) == {"route_id", "account_id", "event"}
                and isinstance(payload.get("event"), dict)
                and isinstance(payload["event"].get("message"), dict)
                and isinstance(payload["event"]["message"].get("media"), dict)
                and payload["event"]["message"]["media"].get("kind") == "voice"
                and isinstance(payload["event"]["message"]["media"].get("media_handle"), str)
                and bool(payload["event"]["message"]["media"]["media_handle"])
                and not payload["event"]["message"].get("outgoing"))
    prepared = _voice_placeholder_event(payload) if is_voice else payload
    with service._store._lock:
        if isinstance(prepared, dict) and set(prepared) == {"route_id", "account_id", "event"}:
            result = _event(service, entry, prepared, now)
        else:
            result = _ingest_locked(service, entry, prepared, now)
    if is_voice:
        msg = payload["event"]["message"]
        key = f"{entry['user_id']}|{entry['account_ref']}|{msg.get('peer_id')}:{msg.get('id')}"
        _voice_retry_queue(service).add(
            key, lambda: False, record={"entry": entry, "payload": payload})
    return result

def _ingest_locked(service, entry, payload, now, *, direction='incoming'):
    if not isinstance(payload, dict) or set(payload) != {'route_id', 'account_id', 'message'}:
        raise PermissionError('inbound_scope_denied')
    message = inbox_message_from_envelope(payload['message'], received_at=now)
    user, account = entry['user_id'], entry['account_ref']
    if (payload['account_id'] != account or message.source != 'telegram' or message.direction != direction
            or not re.fullmatch(r'-?[0-9]+', message.peer_id)
            or not re.fullmatch(re.escape(account + '|' + message.peer_id + ':') + r'[1-9][0-9]*', message.message_id)):
        raise PermissionError('inbound_scope_denied')
    owned = next((a for a in service._store.accounts(user_id=user) if a['id'] == account), None)
    if not owned or owned['provider'] != message.source or not owned['enabled'] or 'read' not in owned['capabilities']:
        raise PermissionError('inbound_scope_denied')
    key = peer_conversation_key(message.source, account, message.peer_id, message.sender,
                                evaluator=store_read_evaluator(service._store))
    cid = service._store.conversation_id_for_key(key, user_id=user)
    room = service._store.conversation(cid, user_id=user) if cid else None
    if (payload['route_id'] != 'telegram'
            or not service._store.route_allowed(user_id=user, source=message.source, route_id=payload['route_id'])
            or (room and (room['account_ref'] != account or room['source'] != message.source
                          or str(room['peer_id']) != message.peer_id or room['route_id'] != payload['route_id']))):
        raise PermissionError('inbound_scope_denied')
    if room and message.sender == message.peer_id:
        label = room.get('display_name') or room['sender']
        if label and label != message.peer_id:
            message = replace(message, sender=label)
    prior = service._store.message(message.message_id, source=message.source, user_id=user)
    if not prior and cid:
        legacy = service._store.message(message.message_id[len(account) + 1:], source=message.source, user_id=user)
        if legacy and legacy['conversation_id'] == cid:
            prior = legacy
    if prior and cid and prior['conversation_id'] == cid:
        if prior['direction'] != direction:
            raise PermissionError('inbound_scope_denied')
        # A replay can carry a newer display name; the stored message remains immutable.
        message = replace(message, sender=prior['sender'])
        if (message.body == '[Voice message]' and prior['body'] != '[Voice message]'):
            logging.getLogger(__name__).warning(
                "Telegram ingress skipped reason=voice_placeholder_would_replace_transcript")
            return {'conversation_id': cid, 'accepted': False, 'draft': None,
                    'account_id': account, 'message_id': prior['message_id']}
        if _superseded_native_delivery(prior, message, payload['message'].get('received_at')):
            # A newer version of this exact owned message is durable.
            # Acknowledge the queued older delivery without rewriting the edit,
            # attachments, read marks, workspace events or conversation state.
            logging.getLogger(__name__).warning("Telegram ingress skipped reason=superseded_native_delivery")
            return {'conversation_id': cid, 'accepted': False, 'draft': None,
                    'account_id': account, 'message_id': message.message_id}
    conversation_id, accepted = service.receive(message, route_id=payload['route_id'], user_id=user,
                                                 account_ref=account, passive=True)
    stored = service._store.message(message.message_id, source=message.source, user_id=user)
    if not stored and prior and prior['conversation_id'] == conversation_id:
        stored = service._store.message(prior['message_id'], source=message.source, user_id=user)
    if (not stored or stored['conversation_id'] != conversation_id or (cid and conversation_id != cid)
            or stored['direction'] != direction or stored['body'] != message.body
            or stored['sender'] != message.sender):
        raise PermissionError('inbound_scope_denied')
    return {'conversation_id': conversation_id, 'accepted': accepted, 'draft': None,
            'account_id': account, 'message_id': message.message_id}


def _event_timestamp(raw, evaluator, parse):
    """Ordinary explicit-offset connector timestamp; no body or auth crosses ABI."""
    ordinary = (re.fullmatch(
        r'([0-9]{4}-[0-9]{2}-[0-9]{2}[T ][0-9]{2}:[0-9]{2}:[0-9]{2})'
        r'(?:[.]([0-9]{1,6}))?(Z|[+-][0-9]{2}:[0-9]{2})', raw)
        if isinstance(raw, str) and len(raw) <= 40 else None)
    if ordinary and evaluator is not None:
        try:
            result = evaluate_result(evaluator, 'telegram_event.parse_timestamp', {'date': raw})
            if (type(result) is not dict or set(result) != {'timestamp'}
                    or type(result['timestamp']) not in (int, float)
                    or not math.isfinite(result['timestamp'])):
                raise CoreBindingError()
        except (CoreBindingError, OverflowError):
            raise ValueError('invalid event date') from None
        return float(result['timestamp'])
    # REMOVE_AFTER 2027-03-31: retain the Python rollback and nonordinary
    # datetime syntax until exact native parity and local timezone custody.
    # Python 3.10 is supported by this package but fromisoformat does not
    # accept the provider's ordinary RFC3339 UTC Z suffix (or arbitrary
    # microsecond widths). Normalize only the ordinary explicit shape.
    if ordinary:
        base, fraction, zone = ordinary.groups()
        raw = base + ('.' + fraction.ljust(6, '0') if fraction else '') + (
            '+00:00' if zone == 'Z' else zone)
    return parse(raw).timestamp()



def enrich_voice_message(message, *, download, transcribe):
    """Enrich a session-host voice message without changing its identity.

    Download/transcription failures are deliberately represented on the same
    attachment.  The caller can safely retry the event; no second message is
    produced and the original voice remains visible meanwhile.
    """
    if not isinstance(message, dict):
        return message
    media = message.get("media")
    if not isinstance(media, dict) or media.get("kind") != "voice":
        return message
    handle = media.get("media_handle")
    if not isinstance(handle, str) or not handle:
        raise ValueError("voice media handle is missing")
    mime = str(media.get("mime_type") or media.get("content_type") or "audio/ogg")
    attachment = {
        "kind": "voice", "content_type": mime,
        "provider_ref": handle, "transcription_status": "retryable",
    }
    try:
        file = download(handle)
        if not isinstance(file, dict):
            raise ValueError("voice download returned no file")
        encoded = file.get("dataBase64") or file.get("data_base64")
        if not isinstance(encoded, str):
            raise ValueError("voice download returned no bytes")
        data = base64.b64decode(encoded, validate=True)
        mime = str(file.get("mimeType") or file.get("mime_type") or mime)
        attachment["content_type"] = mime
        if file.get("filename"):
            attachment["filename"] = str(file["filename"])
        result = transcribe(data, mime)
        transcript = str(result.get("transcript") or "").strip() if isinstance(result, dict) else str(result or "").strip()
        if not transcript:
            raise ValueError("voice transcription returned no text")
        attachment.update(transcript=transcript[:32000], transcription_status="completed")
        body = "[Voice message]\n" + transcript
    except Exception:
        body = "[Voice message]"
    result = dict(message)
    result["body"] = body
    result["attachments"] = [attachment]
    return result

def _event(service, entry, payload, now):
    from datetime import datetime
    store = service._store
    user, account = entry['user_id'], entry['account_ref']
    event = payload['event']
    if (payload['account_id'] != account or payload['route_id'] != 'telegram'
            or not isinstance(event, dict) or not isinstance(event.get('cursor'), str)
            or not re.fullmatch(r'[0-9]{1,20}', event['cursor'])
            or not store.route_allowed(user_id=user, source='telegram', route_id='telegram')
            or not any(a['id'] == account and a['provider'] == 'telegram' and a['enabled']
                       and 'read' in a['capabilities'] for a in store.accounts(user_id=user))):
        raise PermissionError('inbound_scope_denied')
    kind, cursor = event['event_type'], event['cursor']
    result = {'account_id': account, 'cursor': cursor}
    db = store._connection
    if kind == 'message_read' and event.get('inbox') is False:
        store.telegram_mirror_state(user_id=user, account_ref=account, peer_id=str(event['peer_id']),
                                    read_outbox_max_id=event['max_id'])
        return result
    if kind == 'new_message':
        msg = event['message']
        if not isinstance(msg, dict) or type(msg['outgoing']) is not bool:
            raise ValueError('invalid event')
        peer = str(msg['peer_id'])
        direction = 'outgoing' if msg['outgoing'] else 'incoming'
        sender = peer if msg['outgoing'] else str(msg.get('sender_id') or peer)
        envelope = dict(schema='universal.inbox.message.v1', source='telegram', sender=sender, peer_id=peer,
                        message_id=f"{account}|{peer}:{msg['id']}", body=msg.get('body', msg['message']), direction=direction,
                        received_at=_event_timestamp(msg['date'], store_read_evaluator(store), datetime.fromisoformat),
                        provider_reply_to=msg.get('reply_to_msg_id'), reconciliation=msg['outgoing'],
                        attachments=session_event_attachments(msg))
        if not msg['outgoing'] and isinstance(msg.get('media'), dict) and msg['media'].get('kind') == 'voice':
            existing = store.message(envelope['message_id'], source='telegram', user_id=user)
            if existing is not None and msg.get('body') != '[Voice message]':
                with db:
                    db.execute('UPDATE messages SET body=? WHERE user_id=? AND source=? AND message_id=?',
                               (msg['body'], user, 'telegram', envelope['message_id']))
                    db.execute('UPDATE message_attachments SET transcript=?, transcription_status=? '
                               'WHERE user_id=? AND source=? AND message_id=? AND idx=0',
                               (msg['attachments'][0].get('transcript'), 'completed', user, 'telegram', envelope['message_id']))
                result.update(message_id=envelope['message_id'], conversation_id=existing['conversation_id'], accepted=False)
            else:
                result.update(_ingest_locked(service, entry, dict(route_id='telegram', account_id=account,
                                             message=envelope), now, direction=direction))
        else:
            result.update(_ingest_locked(service, entry, dict(route_id='telegram', account_id=account,
                                         message=envelope), now, direction=direction))
        if not msg['outgoing']:
            return result
        origin = event['origin']
        if origin not in ('connector', 'unattributed'):
            raise ValueError('invalid origin')
        key = envelope['message_id']
    elif kind == 'gap_detected':
        key, origin = cursor, 'incomplete'
        result['peers'] = dict(db.execute('''SELECT c.peer_id, MAX(CAST(substr(m.message_id,
            length(rtrim(m.message_id,'0123456789'))+1) AS INTEGER)) FROM conversations c
            JOIN messages m ON c.id=m.conversation_id AND m.user_id=c.user_id
            WHERE c.user_id=? AND c.account_ref=? AND c.source='telegram' AND c.route_id='telegram'
            GROUP BY c.peer_id''', (user, account)))
    else:
        raise ValueError('unsupported event')
    with db:
        db.execute('''CREATE TABLE IF NOT EXISTS telegram_passive_events(
            user_id TEXT, account_ref TEXT, kind TEXT, event_key TEXT, origin TEXT, received_at REAL,
            PRIMARY KEY(user_id, account_ref, kind, event_key))''')
        db.execute('''INSERT INTO telegram_passive_events VALUES(?,?,?,?,?,?)
            ON CONFLICT DO UPDATE SET origin=excluded.origin WHERE excluded.origin='connector' ''',
                   (user, account, kind, key, origin, now))
    return result
