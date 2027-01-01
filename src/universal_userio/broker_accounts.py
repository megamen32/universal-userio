"""Resolve broker account bindings for existing UserIO connector integrations."""
import hmac
import json
import os
import time


def _configuration():
    try:
        entries = json.loads(os.environ.get('USERIO_BROKER_REGISTRATIONS', '{}'))
    except ValueError:
        return {}
    if not isinstance(entries, dict):
        return {}
    return {name: entry for name, entry in entries.items() if isinstance(entry, dict)
            and all(isinstance(entry.get(field), str) and entry[field]
                    for field in ('token_id', 'secret', 'connector_url'))}


def _active_binding(store, rid):
    with store._lock:
        row = store._connection.execute(
            'SELECT * FROM broker_accounts WHERE id=? AND expires>?',
            (rid, time.time())).fetchone()
    if not row:
        return None, None
    entry = _configuration().get(row['consumer'], {})
    if entry.get('token_id') != row['token'] or not _scoped(store, row['token']):
        return None, None
    return row, entry


def _scoped(store, token):
    with store._lock:
        principal = store.authenticate_token_id(token)
        return bool(principal and principal.messenger_grants is not None and not principal.read_only
                    and store._connection.execute(
                        "SELECT 1 FROM api_tokens WHERE id=? AND kind='personal'", (token,)).fetchone())


def connected(store, token):
    if not os.environ.get('USERIO_BROKER_REGISTRATIONS'):
        return []
    entries = _configuration()
    with store._lock:
        rows = store._connection.execute(
            'SELECT * FROM broker_accounts WHERE token=? AND expires>?', (token, time.time())).fetchall()
    return [row for row in rows if entries.get(row['consumer'], {}).get('token_id') == token]


def connector(store, rid, account):
    from .account_links import link_token
    from .connector_contract import HttpConnector

    row, entry = _active_binding(store, rid)
    if row and row['account'] == account:
        return HttpConnector(entry['connector_url'].rstrip('/') + '/accounts/' + rid,
                             token=link_token(entry['secret'], 'execute', rid))


def inbound(store, presented, rid):
    from .account_links import link_token

    row, entry = _active_binding(store, rid)
    if row and hmac.compare_digest(presented, link_token(entry['secret'], 'inbound', row['id'])):
        return [dict(user_id='link_' + row['id'], account_ref=row['account'])]
    return []
