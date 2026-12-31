"""Account-bound passive ingress using a separately configured local secret."""
import base64
from collections import deque
import hmac
import json
import re
import threading
import time
from dataclasses import replace
from pathlib import Path

from .adapters import inbox_message_from_envelope
from .contact_keys import peer_conversation_key
from .rust_core_binding import store_read_evaluator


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
    """Durable, deduplicated retries for voice enrichment."""

    def __init__(self, store=None, work_factory=None, *, retry_delay=5.0):
        self._store = store
        self._work_factory = work_factory
        self._retry_delay = retry_delay
        self._items = deque()
        self._keys = set()
        self._lock = threading.Lock()
        if store is not None:
            with store._connection:
                store._connection.execute("""
                    CREATE TABLE IF NOT EXISTS voice_transcription_retries(
                        retry_key TEXT PRIMARY KEY,
                        entry_json TEXT NOT NULL,
                        payload_json TEXT NOT NULL,
                        next_attempt REAL NOT NULL
                    )
                """)

    @property
    def pending(self):
        if self._store is not None:
            row = self._store._connection.execute(
                "SELECT COUNT(*) FROM voice_transcription_retries").fetchone()
            return row[0]
        with self._lock:
            return len(self._items)

    def add(self, key, work, record=None):
        if self._store is not None:
            if record is None:
                raise ValueError("durable voice retry requires a record")
            with self._store._connection:
                inserted = self._store._connection.execute(
                    """INSERT OR IGNORE INTO voice_transcription_retries
                       VALUES(?,?,?,?)""",
                    (key, json.dumps(record["entry"]), json.dumps(record["payload"]),
                     time.time())).rowcount
            return bool(inserted)
        with self._lock:
            if key in self._keys:
                return False
            self._keys.add(key)
            self._items.append((key, work))
            return True

    def retry_once(self):
        if self._store is None:
            with self._lock:
                if not self._items:
                    return False
                key, work = self._items.popleft()
            try:
                succeeded = bool(work())
            except Exception:
                succeeded = False
            if not succeeded:
                with self._lock:
                    self._items.append((key, work))
                return False
            with self._lock:
                self._keys.discard(key)
            return True

        row = self._store._connection.execute(
            """SELECT retry_key,entry_json,payload_json FROM voice_transcription_retries
               WHERE next_attempt <= ? ORDER BY next_attempt LIMIT 1""",
            (time.time(),)).fetchone()
        if row is None:
            return False
        key, entry_json, payload_json = row
        record = {"entry": json.loads(entry_json), "payload": json.loads(payload_json)}
        try:
            succeeded = bool(self._work_factory(record))
        except Exception:
            succeeded = False
        with self._store._connection:
            if succeeded:
                self._store._connection.execute(
                    "DELETE FROM voice_transcription_retries WHERE retry_key=?", (key,))
            else:
                self._store._connection.execute(
                    "UPDATE voice_transcription_retries SET next_attempt=? WHERE retry_key=?",
                    (time.time() + self._retry_delay, key))
        return succeeded


def _retry_voice_record(service, record):
    entry, original = record["entry"], record["payload"]
    refreshed, failed = _prepare_voice_event(service, entry, original)
    if failed is not None:
        return False
    with service._store._lock:
        _event(service, entry, refreshed, time.time())
    return True


def _voice_retry_queue(service):
    queue = getattr(service, 'voice_retry_queue', None)
    if queue is None:
        queue = VoiceRetryQueue(service._store, lambda record: _retry_voice_record(service, record))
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


def ingest(service, entry, payload, now):
    # Media I/O happens before the store lock. A slow Whisper request therefore
    # cannot stop admission of unrelated messages.
    prepared, retry_message = _prepare_voice_event(service, entry, payload)
    with service._store._lock:
        if isinstance(prepared, dict) and set(prepared) == {'route_id', 'account_id', 'event'}:
            result = _event(service, entry, prepared, now)
        else:
            result = _ingest_locked(service, entry, prepared, now)
    if retry_message is not None:
        key = f"{entry['account_ref']}|{retry_message.get('peer_id')}:{retry_message.get('id')}"
        original = payload

        def retry():
            refreshed, failed = _prepare_voice_event(service, entry, original)
            if failed is not None:
                return False
            with service._store._lock:
                _event(service, entry, refreshed, now)
            return True

        _voice_retry_queue(service).add(
            key, retry, record={"entry": entry, "payload": original})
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
        if _superseded_native_delivery(prior, message, payload['message'].get('received_at')):
            # A newer version of this exact owned message is durable.
            # Acknowledge the queued older delivery without rewriting the edit,
            # attachments, read marks, workspace events or conversation state.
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
        transcript = str(transcribe(data, mime) or "").strip()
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
                        received_at=datetime.fromisoformat(msg['date']).timestamp(),
                        provider_reply_to=msg.get('reply_to_msg_id'), reconciliation=msg['outgoing'],
                        attachments=msg.get('attachments', []))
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
