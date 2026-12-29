"""Account operations of an account that has no v1 connector for them.

Everything here is answered from UserIO's own store and its existing contact
resolution, so an account behaves the same way for a consumer before and after
it moves to a session host. Operations that need the provider are not offered.
"""
from __future__ import annotations

import re
import time
from datetime import datetime, timezone

from .rust_core_binding import CoreBindingError

#: A message older than this is a late history import, not something that just happened.
FRESH_SECONDS = 86400
#: How long a consumer may stay away before it has to repair from history.
KEEP_SECONDS = 14 * 86400

# Connectors may store just the provider message ID; history adds a prefix.
_RECEIPT = re.compile(r'(?:telegram-qr:[^:]*:([1-9][0-9]*):|(?:telegram-history:.*:)?([1-9][0-9]*)\Z)')

_SCHEMA = f"""
CREATE TABLE IF NOT EXISTS account_feeds (
    user_id TEXT NOT NULL, account_ref TEXT NOT NULL, pruned INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(user_id,account_ref));
CREATE TABLE IF NOT EXISTS account_feed (
    seq INTEGER PRIMARY KEY AUTOINCREMENT, user_id TEXT NOT NULL, account_ref TEXT NOT NULL,
    kind TEXT NOT NULL, conversation_id TEXT NOT NULL DEFAULT '', message_id TEXT NOT NULL DEFAULT '',
    peer_id TEXT NOT NULL DEFAULT '', through INTEGER NOT NULL DEFAULT 0, at REAL NOT NULL);
CREATE INDEX IF NOT EXISTS account_feed_idx ON account_feed(user_id,account_ref,seq);
CREATE TRIGGER IF NOT EXISTS account_feed_message AFTER INSERT ON messages
WHEN NEW.received_at > CAST(strftime('%s','now') AS REAL) - {FRESH_SECONDS} BEGIN
    INSERT INTO account_feed(user_id,account_ref,kind,conversation_id,message_id,at)
    SELECT NEW.user_id,c.account_ref,'message',NEW.conversation_id,NEW.message_id,
           CAST(strftime('%s','now') AS REAL)
    FROM conversations c JOIN account_feeds f ON f.user_id=c.user_id AND f.account_ref=c.account_ref
    WHERE c.user_id=NEW.user_id AND c.id=NEW.conversation_id;
END;
CREATE TRIGGER IF NOT EXISTS account_feed_read_new AFTER INSERT ON telegram_read_state
WHEN NEW.outbox_max > 0 BEGIN
    INSERT INTO account_feed(user_id,account_ref,kind,peer_id,through,at)
    SELECT f.user_id,f.account_ref,'read',NEW.peer_id,NEW.outbox_max,CAST(strftime('%s','now') AS REAL)
    FROM account_feeds f WHERE f.user_id=NEW.user_id AND f.account_ref=NEW.account_ref;
END;
CREATE TRIGGER IF NOT EXISTS account_feed_read AFTER UPDATE OF outbox_max ON telegram_read_state
WHEN NEW.outbox_max > OLD.outbox_max BEGIN
    INSERT INTO account_feed(user_id,account_ref,kind,peer_id,through,at)
    SELECT f.user_id,f.account_ref,'read',NEW.peer_id,NEW.outbox_max,CAST(strftime('%s','now') AS REAL)
    FROM account_feeds f WHERE f.user_id=NEW.user_id AND f.account_ref=NEW.account_ref;
END;
"""


def offered(api, account_ref):
    """The operations this account can really do, by name."""
    account = api._account(account_ref)
    can = api.capabilities(account_ref)
    ready = account['enabled'] and account['provider'] == 'telegram'
    return {
        'account_events': ready, 'read_receipts': ready, 'reconcile': ready,
        'history_page': ready, 'conversation': ready,
        'profile': ready and can['first_contact']['operations']['resolve']['allowed'],
        'first_contact': ready and can['first_contact']['allowed'],
        'group_reply': ready and can['operations']['reply']['allowed'],
    }


def execute(api, account_ref, operation, data):
    if operation != 'conversation' and not offered(api, account_ref).get(operation):
        raise ValueError('unsupported_operation')
    return _OPERATIONS[operation](api, account_ref, data)


def _follow(api, account_ref):
    """Record from now on. The feed costs nothing for accounts nobody follows."""
    db = api.store._connection
    if not api.store._table_exists('account_feeds'):
        db.executescript(_SCHEMA)
    with db:
        db.execute('INSERT OR IGNORE INTO account_feeds(user_id,account_ref) VALUES(?,?)',
                   (api.user, account_ref))
        stale = db.execute('SELECT MAX(seq) FROM account_feed WHERE user_id=? AND account_ref=? AND at<?',
                           (api.user, account_ref, time.time() - KEEP_SECONDS)).fetchone()[0]
        if stale:
            db.execute('DELETE FROM account_feed WHERE user_id=? AND account_ref=? AND seq<=?',
                       (api.user, account_ref, stale))
            db.execute('UPDATE account_feeds SET pruned=? WHERE user_id=? AND account_ref=?',
                       (stale, api.user, account_ref))


def _events(api, account_ref, data):
    limit = _limit(data)
    after = data.get('after')
    if after is not None and (type(after) is not int or not 0 <= after < 2**63):
        raise ValueError('invalid_event_cursor')
    scope = (api.user, account_ref)
    with api.store._lock:
        _follow(api, account_ref)
        db = api.store._connection
        pruned = db.execute('SELECT pruned FROM account_feeds WHERE user_id=? AND account_ref=?',
                            scope).fetchone()[0]
        head = db.execute('SELECT MAX(seq) FROM account_feed WHERE user_id=? AND account_ref=?',
                          scope).fetchone()[0] or pruned
        after = head if after is None else after
        rows = db.execute('SELECT * FROM account_feed WHERE user_id=? AND account_ref=? '
                          'AND seq>? ORDER BY seq LIMIT ?', (*scope, after, limit)).fetchall()
    if after > head or after < pruned:
        return {'head': head, 'next_cursor': head, 'events': [], 'gap': True}
    events = [event for event in (_event(api, account_ref, row) for row in rows) if event]
    return {'head': head, 'next_cursor': rows[-1]['seq'] if rows else after,
            'events': events, 'gap': False}


def _event(api, account_ref, row):
    if row['kind'] == 'read':
        return {'cursor': row['seq'], 'type': 'read', 'peer_ref': row['peer_id'],
                'through': str(row['through'])}
    try:
        conv = api._conversation(account_ref, row['conversation_id'])
        message = _message(api._project(conv, api._message(conv, row['message_id']),read_projection=True))
    except CoreBindingError:
        # A native failure is not a deleted event: refuse the page instead of
        # silently advancing its cursor beyond an unprojected message.
        raise
    except (KeyError, ValueError):
        return None  # Deleted since, or a local note without a provider id.
    event = {'cursor': row['seq'], 'type': 'outgoing' if message['outgoing'] else 'incoming',
             'message': message}
    return event | ({'origin': 'unattributed'} if message['outgoing'] else {})


def _message(seen):
    source, sender = seen['source'], str(seen['author']['id'])
    return {'message_ref': source['provider_message_id'], 'peer_ref': source['peer_id'],
            'text': seen['text'], 'outgoing': source['direction'] == 'outgoing',
            'sender': int(sender) if re.fullmatch(r'-?[0-9]+', sender) else None,
            'date': datetime.fromtimestamp(seen['at'], timezone.utc).isoformat(), 'service': False}


def _history(api, account_ref, data):
    limit = _limit(data)
    cursor = data.get('cursor') or ''
    conv = _known(api, account_ref, data['peer_ref'])
    if conv is None:
        return {'messages': [], 'next_cursor': None}
    page = api._stored_history(account_ref, conv, limit=limit, cursor=cursor)
    newest_first = [_message(seen) for seen in reversed(page['messages'])]
    return {'messages': newest_first, 'next_cursor': page['next_cursor'] or None}


def _reconcile(api, account_ref, data):
    """What became of one prepared message, from its own durable draft."""
    try:
        draft = api.store.draft(data['request_id'], user_id=api.user)
    except KeyError:
        return {'status': 'absent', 'peer_ref': data['peer_ref']}
    conv = api._conversation(account_ref, draft.conversation_id)
    if str(conv['peer_id']) != data['peer_ref']:
        raise ValueError('chat_mismatch')
    if draft.status in {'sending', 'delivery_unknown'}:
        api.service.reconcile_draft_delivery(draft.id, user_id=api.user, provider_history=True)
        draft = api.store.draft(draft.id, user_id=api.user)
    receipt = _RECEIPT.match(draft.receipt)
    if draft.status == 'approved' and receipt:
        return {'status': 'sent', 'message_ref': receipt[1] or receipt[2], 'peer_ref': data['peer_ref']}
    status = 'absent' if draft.status == 'proposed' else 'unknown'
    return {'status': status, 'peer_ref': data['peer_ref']}


def _conversation(api, account_ref, data):
    conv = _known(api, account_ref, data['peer_ref'])
    if conv is None:
        raise KeyError('conversation_not_found')
    return {'conversation_id': conv['id'], 'peer_ref': data['peer_ref']}


def _profile(api, account_ref, data):
    """Who this is. Looking up a name also remembers the chat, so the peer can be written to later."""
    peer = data['peer_ref']
    if not data.get('identifier'):
        conv = _known(api, account_ref, peer)
        if conv is None:
            raise KeyError('conversation_not_found')
        return {'profile': {'id': int(peer), 'name': str(conv['sender']), 'username': None}}
    found = remember(api, account_ref, peer, data['identifier'])
    return {'profile': {'id': int(peer), 'name': found.display_name,
                        'username': found.detail.get('username') or None}}


def remember(api, account_ref, peer, identifier):
    """Resolve a name and keep its chat. Nothing is sent."""
    starter = api.service.contact_starter
    found = starter.resolve(user_id=api.user, account_ref=account_ref, identifier=identifier)
    if found.peer_id != peer:
        raise ValueError('chat_mismatch')
    starter.conversation(found, user_id=api.user)
    return found


def _known(api, account_ref, peer):
    with api.store._lock:
        row = api.store._connection.execute(
            'SELECT id FROM conversations WHERE user_id=? AND account_ref=? AND peer_id=? '
            'ORDER BY updated_at DESC LIMIT 1', (api.user, account_ref, peer)).fetchone()
    return api._conversation(account_ref, row['id']) if row else None


def _limit(data):
    limit = data.get('limit', 50)
    if type(limit) is not int or not 1 <= limit <= 100:
        raise ValueError('limit_must_be_1_to_100')
    return limit


_OPERATIONS = {'account_events': _events, 'history_page': _history, 'reconcile': _reconcile,
               'conversation': _conversation, 'profile': _profile}
