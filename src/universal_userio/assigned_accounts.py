"""Accounts the broker assigned to a consumer: one connector serves them, the consumer's key alone gets them."""
import hashlib
import hmac
import json
import os
import re
import secrets
import time

from .account_links import Denied, _Unconfigured, require
from .connector_contract import HttpConnector

HOST = re.compile(r'[0-9a-f-]{36}')
REF = re.compile(r'telegram:[1-9][0-9]*')


def keys():
    """The consumer behind each API key that may get assigned accounts: `{token id: {'consumer': name}}`."""
    try:
        raw = json.loads(os.environ.get('USERIO_ASSIGNED_KEYS', '{}'))
    except ValueError:
        raw = None
    pairs = raw.items() if isinstance(raw, dict) else ()
    return {token: key['consumer'] for token, key in pairs if isinstance(token, str) and token
            and isinstance(key, dict) and isinstance(key.get('consumer'), str) and key['consumer']}


def connected(store, token):
    """`(shadow user, account)` of the assigned accounts this API key may use."""
    consumer = keys().get(token)
    if not consumer:
        return []
    with store._lock:
        rows = store._connection.execute('SELECT host_account,account FROM assigned_accounts WHERE consumer=? ORDER BY account', (consumer,)).fetchall()
    return [('assigned_' + row['host_account'], row['account']) for row in rows]


def assigned_token(secret, purpose, host_account):
    """A credential of one account and one direction; derived from the shared secret, nothing to store."""
    return f'{host_account}.' + hmac.new(secret.encode(), f'{purpose}:{host_account}'.encode(), hashlib.sha256).hexdigest()


def _account_of(store, host_account):
    with store._lock:
        row = store._connection.execute('SELECT account FROM assigned_accounts WHERE host_account=?', (host_account,)).fetchone()
    return row and row['account']


def connector(store, user_id, account_ref):
    """The connector of an assigned account; looked up each time, so accounts need no restart."""
    host = str(user_id).removeprefix('assigned_')
    if host == user_id or not HOST.fullmatch(host) or _account_of(store, host) != account_ref:
        return None
    base, secret = (os.environ.get(name, '') for name in ('USERIO_ASSIGNED_CONNECTOR_URL', 'USERIO_ASSIGNED_SECRET'))
    if not base or not secret:
        return _Unconfigured()
    return HttpConnector(f"{base.rstrip('/')}/assigned/{host}", token=assigned_token(secret, 'execute', host))


def inbound(store, presented):
    """The one account whose events this credential may bring, as an inbound registration."""
    secret = os.environ.get('USERIO_ASSIGNED_SECRET', '')
    found = re.fullmatch(r'Bearer ([0-9a-f-]{36})\.([0-9a-f]{64})', presented)
    if not secret or not found or not hmac.compare_digest(found[2], assigned_token(secret, 'inbound', found[1])[len(found[1]) + 1:]):
        return []
    account = _account_of(store, found[1])
    return [dict(user_id='assigned_' + found[1], account_ref=account)] if account else []


class Assigned:
    def __init__(self, store):
        self.store, self.db = store, store._connection

    def serve(self, data):
        """What the connector of a consumer asks every few seconds. It holds the shared secret and
        names accounts the broker assigned; each one becomes the consumer's key's alone, and an
        account that is somebody's already is refused and left alone."""
        consumer, serving, gone = data['consumer'], data['serving'], data['gone']
        require(isinstance(consumer, str) and 0 < len(consumer) <= 128 and consumer == consumer.strip())
        require(isinstance(serving, list) and len(serving) <= 256 and isinstance(gone, list) and len(gone) <= 1024)
        secret = os.environ['USERIO_ASSIGNED_SECRET']
        with self.store._lock, self.db:
            self.db.execute('BEGIN IMMEDIATE')
            for host in gone:
                require(isinstance(host, str) and HOST.fullmatch(host))
                self._forget(host, consumer)
            served, refused = [], []
            for row in serving:
                require(isinstance(row, dict) and set(row) == {'host_account', 'account_ref', 'display_name'})
                host, ref, name = row['host_account'], row['account_ref'], row['display_name']
                require(isinstance(host, str) and HOST.fullmatch(host) and isinstance(ref, str) and REF.fullmatch(ref)
                        and isinstance(name, str) and 0 < len(name) <= 128 and name == name.strip())
                known = self.db.execute('SELECT consumer FROM assigned_accounts WHERE host_account=?', (host,)).fetchone()
                if (known and known['consumer'] != consumer) or (not known and self._taken(host, ref)):
                    refused.append(host)
                    continue
                if not known:
                    self._register(host, consumer, ref, name)
                served.append(dict(host_account=host, account_ref=ref, connector_token=assigned_token(secret, 'execute', host),
                                   inbound_token=assigned_token(secret, 'inbound', host)))
            known = [row['host_account'] for row in self.db.execute(
                'SELECT host_account FROM assigned_accounts WHERE consumer=? ORDER BY host_account', (consumer,))]
            return dict(served=served, refused=refused, known=known)

    def _taken(self, host, ref):
        """An account that is somebody's already: the owner's own, or a person's link to it."""
        return bool(self.db.execute('SELECT 1 FROM provider_accounts WHERE id=? OR credential_ref=?',
                                    (ref, 'session-host:' + host)).fetchone() or self.db.execute(
            "SELECT 1 FROM account_links WHERE account=? AND reason='logout_pending'", (ref,)).fetchone())

    def _register(self, host, consumer, ref, name):
        user, now = 'assigned_' + host, time.time()
        self.db.execute('''INSERT OR IGNORE INTO users(id,username,password_salt,password_hash,password_iterations,
            role,created_at,updated_at,auth_kind) VALUES(?,?,?, ?,1,'user',?,?,'account_link')''',
            (user, user, secrets.token_bytes(16), secrets.token_bytes(32), now, now))
        self.db.execute("INSERT INTO provider_accounts VALUES(?,?,'telegram',?,1,1,?,1)", (user, ref, name, 'session-host:' + host))
        self.db.execute("INSERT INTO channel_routes VALUES(?,'telegram','telegram')", (user,))
        self.db.execute('INSERT INTO assigned_accounts VALUES(?,?,?)', (host, consumer, ref))

    def _forget(self, host, consumer):
        if self.db.execute('DELETE FROM assigned_accounts WHERE host_account=? AND consumer=?', (host, consumer)).rowcount:
            user = 'assigned_' + host
            self.db.execute('DELETE FROM provider_accounts WHERE user_id=?', (user,))
            self.db.execute('DELETE FROM channel_routes WHERE user_id=?', (user,))


def handle(http, store, op, presented):
    def reply(status, body):
        http._reply(status, body, {'Cache-Control': 'no-store'})
    try:
        secret = os.environ.get('USERIO_ASSIGNED_SECRET', '')
        require(secret and op == 'internal/serve' and presented.startswith('Bearer ')
                and hmac.compare_digest(presented.encode(), b'Bearer ' + secret.encode()), 403)
        require(0 < int(http.headers.get('Content-Length', '0')) <= 1048576)
        reply(200, Assigned(store).serve(http._json()))
    except Denied as error:
        reply(error.args[0], {'error': 'assigned_denied'})
    except (ValueError, TypeError, KeyError):
        reply(400, {'error': 'invalid_request'})
    except Exception:
        reply(503, {'error': 'temporarily_unavailable'})
