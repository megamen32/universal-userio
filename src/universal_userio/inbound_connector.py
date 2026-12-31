"""Account-bound passive ingress using a separately configured local secret."""
import hmac
import json
import math
import re
from dataclasses import replace
from pathlib import Path

from .adapters import inbox_message_from_envelope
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


def ingest(service, entry, payload, now):
    # Serialize the replay-version check and passive receipt with live-history
    # ingestion; otherwise a refresh may edit the row between check and receive.
    with service._store._lock:
        if isinstance(payload, dict) and set(payload) == {'route_id', 'account_id', 'event'}:
            return _event(service, entry, payload, now)
        return _ingest_locked(service, entry, payload, now)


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
                        message_id=f"{account}|{peer}:{msg['id']}", body=msg['message'], direction=direction,
                        received_at=_event_timestamp(msg['date'], store_read_evaluator(store), datetime.fromisoformat),
                        provider_reply_to=msg.get('reply_to_msg_id'), reconciliation=msg['outgoing'])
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
