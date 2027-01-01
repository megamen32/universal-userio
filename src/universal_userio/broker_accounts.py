"""Opt-in registration of broker accounts for exactly one scoped personal key."""
import hmac
import json
import os
import re
import secrets
import time
from urllib.parse import urlsplit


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


def _register(store, data, entry):
    from .account_links import link_token, require

    consumer, host, ref, active = (data[key] for key in ('consumer', 'host_account', 'account_ref', 'active'))
    token = entry['token_id']
    require(isinstance(host, str) and 0 < len(host) <= 256
            and isinstance(ref, str) and re.fullmatch(r'telegram:[1-9][0-9]{0,18}', ref)
            and type(active) is bool)
    with store._lock, store._connection as db:
        # Serialize the uniqueness check with the insert even across connections.
        db.execute('BEGIN IMMEDIATE')
        require(_scoped(store, token), 403)
        row = db.execute('SELECT * FROM broker_accounts WHERE host=? OR account=?', (host, ref)).fetchone()
        if row:
            require((row['consumer'], row['token'], row['host'], row['account']) ==
                    (consumer, token, host, ref), 409)
            rid = row['id']
            db.execute('UPDATE broker_accounts SET expires=? WHERE id=?',
                       (time.time() + 900 if active else 0, rid))
        elif active:
            credential = 'session-host:' + host
            require(not db.execute('SELECT 1 FROM provider_accounts WHERE id=? OR credential_ref=?',
                                   (ref, credential)).fetchone(), 409)
            require(not db.execute("SELECT 1 FROM account_links WHERE account=? AND reason='logout_pending'",
                                   (ref,)).fetchone(), 409)
            rid = secrets.token_hex(16)
            user = 'link_' + rid
            now = time.time()
            db.execute('''INSERT INTO users(id,username,password_salt,password_hash,password_iterations,
                role,created_at,updated_at,auth_kind) VALUES(?,?,?,?,1,'user',?,?,'account_link')''',
                (user, user, secrets.token_bytes(16), secrets.token_bytes(32), now, now))
            db.execute("INSERT INTO provider_accounts VALUES(?,?,'telegram','Telegram',1,1,?,1)",
                       (user, ref, credential))
            db.execute("INSERT INTO channel_routes VALUES(?,'telegram','telegram')", (user,))
            db.execute('INSERT INTO broker_accounts VALUES(?,?,?,?,?,?)',
                       (rid, consumer, token, host, ref, now + 900))
    result = dict(account_ref=ref, active=active)
    if active:
        result.update(id=rid, connector_token=link_token(entry['secret'], 'execute', rid),
                      inbound_token=link_token(entry['secret'], 'inbound', rid))
    return result


def handle(http, store, presented, service_token):
    from .account_links import Denied, require

    try:
        entries = _configuration()
        require(entries, 404)
        require(0 < int(http.headers.get('Content-Length', '0')) <= 8192)
        data = http._json()
        require(isinstance(data, dict) and set(data) == {'consumer', 'host_account', 'account_ref', 'active'})
        entry = entries.get(data['consumer'])
        require(entry and entry['secret'] not in (service_token, os.environ.get('USERIO_LINK_SECRET'))
                and all(other.get('secret') != entry['secret'] for name, other in entries.items()
                        if name != data['consumer'])
                and hmac.compare_digest(presented.encode(), ('Bearer ' + entry['secret']).encode())
                and store.authenticate_token(entry['secret']) is None, 403)
        base = urlsplit(entry['connector_url'])
        require(base.scheme in ('http', 'https') and base.hostname and not base.username
                and not base.password and not base.query and not base.fragment, 503)
        result = _register(store, data, entry)
        status = 200
    except Denied as exc:
        status, result = exc.args[0], {'error': 'registration_denied'}
    except (ValueError, KeyError, TypeError):
        status, result = 400, {'error': 'invalid_request'}
    except Exception:
        status, result = 503, {'error': 'temporarily_unavailable'}
    http._reply(status, result, {'Cache-Control': 'no-store'})
