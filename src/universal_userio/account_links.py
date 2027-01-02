"""Account consent at the existing HTTP, SQLite and messenger boundaries."""
import hashlib
import hmac
import json
import os
import re
import secrets
import time
from dataclasses import replace
from urllib.parse import urlsplit
from urllib.request import Request, urlopen

from .connector_contract import ConnectorError, HttpConnector


class Denied(Exception):
    pass


def require(ok, status=400):
    if not ok:
        raise Denied(status)


LINK_OPERATIONS = {
    'capabilities', 'history', 'events', 'resolve', 'media', 'propose', 'get', 'approve',
    'has_contacted', 'upload', 'upload_status', 'account_read', 'account_write',
    'userio.draft.status', 'userio.contacts.resolve', 'userio.messages.prepare', 'userio.messages.send',
}


LINK_TOOLS = {op if op.startswith('userio.') else 'userio.messenger.' + op for op in LINK_OPERATIONS}


def connected(store, principal):
    token = getattr(principal, 'token_id', None)
    if not token or principal.messenger_accounts is None or principal.read_only:
        return []
    from .broker_accounts import connected as broker_connected
    with store._lock:
        links = store._connection.execute(
            "SELECT id,account FROM account_links WHERE token=? AND state='connected'", (token,)).fetchall()
    return links + broker_connected(store, token)


def linked_principal(store, principal, operation, args):
    if operation not in LINK_OPERATIONS or args.get('operation') in ('set_profile', 'set_showcase'):
        return principal
    if operation == 'propose' and args.get('action') not in ('reply', 'file'):
        return principal
    table, value = None, args.get('account_ref')
    if operation in ('get', 'approve'):
        table, value = 'messenger_actions', args.get('action_id')
    elif operation == 'userio.messages.send':
        table, value = 'drafts', args.get('draft_id')
    elif operation == 'userio.draft.status' or (operation == 'userio.messages.prepare' and not value):
        table, value = 'conversations', args.get('conversation_id')
    if not isinstance(value, str):
        return principal
    for row in connected(store, principal):
        profile, ref = 'link_' + row['id'], row['account']
        if table:
            with store._lock:
                if not store._table_exists(table) or not store._connection.execute(
                        f'SELECT 1 FROM {table} WHERE user_id=? AND id=?', (profile, value)).fetchone():
                    continue
        elif value != ref:
            continue
        grant = dict(account_ref=ref, access='read_write', chats=None, linked=True)
        return replace(principal, user_id=profile, username=profile, role='user',
                       messenger_accounts=(ref,), messenger_grants=(grant,))
    return principal


def scoped_accounts(store, principal):
    accounts = [a for a in store.accounts(user_id=principal.user_id) if a['id'] in principal.messenger_accounts]
    for row in connected(store, principal):
        accounts.extend(a for a in store.accounts(user_id='link_' + row['id']) if a['id'] == row['account'])
    return {'ok': True, 'accounts': [{k: v for k, v in a.items() if k != 'credential_ref'} for a in accounts]}


def link_token(secret, purpose, rid):
    """A credential of one link and one direction; nothing to store, void once the link ends."""
    return f'{rid}.' + hmac.new(secret.encode(), f'{purpose}:{rid}'.encode(), hashlib.sha256).hexdigest()


def _account_of(store, rid):
    with store._lock:
        row = store._connection.execute(
            "SELECT account FROM account_links WHERE id=? AND state='connected'", (rid,)).fetchone()
    return row and row['account']


class _Unconfigured:
    def capabilities(self):
        raise ConnectorError('unavailable')


def link_connector(store, user_id, account_ref):
    """The connector of a connected link; looked up each time, so links need no restart."""
    rid = str(user_id).removeprefix('link_')
    if rid == user_id:
        return None
    if _account_of(store, rid) != account_ref:
        from .broker_accounts import connector
        return connector(store, rid, account_ref)
    base, secret = (os.environ.get(name, '') for name in ('USERIO_LINK_CONNECTOR_URL', 'USERIO_LINK_SECRET'))
    if not base or not secret:
        return _Unconfigured()
    return HttpConnector(f"{base.rstrip('/')}/links/{rid}", token=link_token(secret, 'execute', rid))


def inbound(store, presented):
    """The one link whose events this credential may bring, as an inbound registration."""
    secret = os.environ.get('USERIO_LINK_SECRET', '')
    found = re.fullmatch(r'Bearer (([0-9a-f]{32})\.[0-9a-f]{64})', presented)
    if not found:
        return []
    if not secret or not hmac.compare_digest(found[1], link_token(secret, 'inbound', found[2])):
        from .broker_accounts import inbound as broker_inbound
        return broker_inbound(store, found[1], found[2])
    account = _account_of(store, found[2])
    return [dict(user_id='link_' + found[2], account_ref=account)] if account else []


BROWSER_OPERATIONS = {'claim', 'status', 'consent', 'cancel', 'revoke'}


class Links:
    def __init__(self, store, keys, origin, connector):
        self.store, self.keys, self.origin, self.connector = store, keys, origin, connector
        self.db = store._connection

    def _key(self, token):
        key = self.keys.get(token)
        require(key and self.db.execute("""SELECT 1 FROM api_tokens WHERE id=? AND kind='personal'
            AND scope IN ('messenger_actions','scoped_messenger') AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at>?)""",
            (token, time.time())).fetchone(), 403)
        return key

    def _row(self, rid):
        row = self.db.execute('SELECT * FROM account_links WHERE id=?', (rid,)).fetchone()
        require(row, 404)
        if row['state'] == 'awaiting_person' and row['expires'] <= time.time():
            self._end(rid, 'expired')
            return self._row(rid)
        return row

    def _end(self, rid, state, reason=None):
        self.db.execute('UPDATE account_links SET state=?,reason=?,ticket=NULL WHERE id=?', (state,reason,rid))

    def _view(self, rid, person=False):
        r = self._row(rid)
        out = dict(request_id=rid, state=r['state'])
        if person:
            out.update(name=self.keys.get(r['token'], {}).get('name','Product'),
                       return_url=r['destination']+'?request_id='+rid, consent=bool(r['consent']))
        if r['state'] == 'awaiting_person':
            out.update(expires_at=r['expires'])
            if r['ticket'] and not person:
                out.update(link=self.origin+'/account-link/#'+r['ticket'])
        elif r['state'] == 'connected':
            out.update(account_ref=r['account'],display_name=r['name'],
                       premium=None if r['premium'] is None else bool(r['premium']))
        elif r['reason']:
            out.update(reason=r['reason'])
        return out

    def product(self, principal, op, data):
        require(principal, 403)
        token = principal.token_id
        with self.store._lock, self.db:
            key = self._key(token)
            if op in {'cancel','revoke'}:
                self.db.execute('BEGIN IMMEDIATE')
            require(all(isinstance(v,str) and 0<len(v)<=1024 for v in data.values()))
            if op == 'start':
                require(set(data)=={'return_url','product_id','idempotency_key'})
                dest = data['return_url']
                url = urlsplit(dest)
                require(isinstance(key['returns'],list) and dest in key['returns'] and url.scheme=='https'
                        and url.hostname and not url.username and '?' not in dest and '#' not in dest)
                self.db.execute('''INSERT INTO account_links(id,token,attempt,product_id,destination,expires,ticket)
                    VALUES(?,?,?,?,?,?,?) ON CONFLICT(token,attempt) DO NOTHING''',
                    (secrets.token_hex(16),token,data['idempotency_key'],data['product_id'],dest,
                     int(time.time())+600,secrets.token_urlsafe(32)))
            else:
                require(op in {'read','cancel','revoke'} and (set(data)=={'request_id'} or
                        op=='read' and set(data)=={'idempotency_key'}))
            field = 'attempt' if 'idempotency_key' in data else 'id'
            row = self.db.execute(f'SELECT * FROM account_links WHERE token=? AND {field}=?',
                                  (token,data.get('idempotency_key') or data.get('request_id'))).fetchone()
            require(row,404)
            if op=='start':
                require((row['product_id'],row['destination'])==(data['product_id'],dest),409)
            rid = row['id']
            self._transition(rid,op)
        return self._readback(rid,False)

    def _transition(self,rid,op):
        row = self._row(rid)
        if op=='cancel':
            require(row['state'] in {'awaiting_person','cancelled','expired'},409)
            if row['state']=='awaiting_person': self._end(rid,'cancelled')
        if op in {'revoke','ended'}:
            require(row['state'] in {'connected','disconnected'},409)
            if row['state']=='connected':
                self.db.execute('DELETE FROM provider_accounts WHERE user_id=?',('link_'+rid,))
                self.db.execute('DELETE FROM channel_routes WHERE user_id=?',('link_'+rid,))
                self._end(rid,'disconnected','session_ended' if op=='ended' else 'logout_pending')

    def _readback(self,rid,person):
        with self.store._lock, self.db:
            row = self._row(rid)
        confirmed = False
        if row['reason']=='logout_pending':
            try:
                confirmed = self.connector('logout',rid,row['host_account'])=='revoked'
            except (OSError, ValueError, KeyError, TypeError):
                confirmed = False
            if confirmed:
                with self.store._lock, self.db:
                    self._end(rid,'disconnected','revoked')
        elif row['state']=='connected':
            try:
                status = self.connector('probe', rid, row['host_account'])
            except (OSError, ValueError, KeyError, TypeError):
                status = None
            confirmed = status == 'active'
            if status == 'ended':
                with self.store._lock, self.db:
                    self._transition(rid,'ended')
        with self.store._lock, self.db:
            view = self._view(rid, person)
            if view['state'] == 'connected':
                view['confirmed'] = confirmed
            return view

    def serve(self, op, data):
        """What the connector of the links asks for. It holds the shared secret and names no browser:
        the person's consent is on record, and a login has to end well after a lost page or restart."""
        with self.store._lock, self.db:
            self.db.execute('BEGIN IMMEDIATE')
            if op == 'links':
                return self._links(data['holding'])
            rid = data['request_id']
            row = self._row(rid)
            if op == 'finish' and (row['state'], row['host_account']) == ('connected', data['host_account']):
                return self._view(rid, True)
            if op in {'finish', 'fail'}:
                require(row['state'] == 'awaiting_person', 409)
                require(row['consent'] and row['browser'], 403)
                if op == 'finish':
                    self._key(row['token'])
                    self._finish(rid, data)
                else:
                    in_use = data.get('reason') == 'account_in_use'
                    self._end(rid, 'failed', 'account_in_use' if in_use else 'login_failed')
            elif op == 'settled':
                require(row['state'] != 'awaiting_person', 409)
                self.db.execute('UPDATE account_links SET login=0 WHERE id=?', (rid,))
            elif op == 'left':
                if row['reason'] == 'logout_pending':
                    self._end(rid, 'disconnected', 'revoked')
            else:
                require(op == 'session-ended', 404)
                require(row['host_account'] == data['host_account'], 403)
                self._transition(rid, 'ended')
            return self._view(rid, True)

    def _links(self, holding):
        """connected: to serve; open: logins to carry on or clean up; leaving: to log out again;
        gone: ended links whose files the connector may delete."""
        self.db.execute("UPDATE account_links SET state='expired',ticket=NULL "
                        "WHERE state='awaiting_person' AND expires<=?", (time.time(),))
        rows = self.db.execute("""SELECT id AS request_id,state,reason,login,account AS account_ref,host_account
            FROM account_links WHERE state='connected' OR login OR reason='logout_pending'""").fetchall()
        def pick(wanted, *fields):
            return [{name: row[name] for name in ('request_id', *fields)} for row in rows if wanted(row)]
        connected = pick(lambda r: r['state'] == 'connected', 'account_ref', 'host_account')
        secret = os.environ['USERIO_LINK_SECRET']
        for row in connected:
            row.update(connector_token=link_token(secret, 'execute', row['request_id']),
                       inbound_token=link_token(secret, 'inbound', row['request_id']))
        busy = {row['request_id'] for row in rows}
        known = self.db.execute('SELECT id FROM account_links WHERE id IN (SELECT value FROM json_each(?))',
                                (json.dumps(holding),)).fetchall()
        return dict(connected=connected, open=pick(lambda r: r['login'], 'state'),
                    leaving=pick(lambda r: r['reason'] == 'logout_pending', 'host_account'),
                    gone=[dict(request_id=r['id']) for r in known if r['id'] not in busy])

    def browser(self,op,data):
        browser = data['browser']
        require(re.fullmatch('[0-9a-f]{64}',browser))
        with self.store._lock, self.db:
            require(op in BROWSER_OPERATIONS,404)
            if op in {'consent','cancel','revoke'}:
                self.db.execute('BEGIN IMMEDIATE')
            if op=='claim':
                row = self.db.execute('SELECT id FROM account_links WHERE ticket=?',(data['ticket'],)).fetchone()
                require(row,403)
                rid = row['id']
                require(self.db.execute('UPDATE account_links SET ticket=NULL,browser=? WHERE id=? AND ticket=?',
                                        (browser,rid,data['ticket'])).rowcount,403)
            else:
                rid = data['request_id']
            r = self._row(rid)
            require(r['browser'] and hmac.compare_digest(r['browser'],browser),403)
            if op=='consent':
                self._key(r['token'])
                require(r['state']=='awaiting_person',409)
                # From here on a login may exist, until the connector reports it settled.
                self.db.execute('UPDATE account_links SET consent=1,login=1 WHERE id=?',(rid,))
            else:
                self._transition(rid,op)
            if op!='revoke' and not (op=='status' and (r['state']=='connected' or r['reason']=='logout_pending')):
                return self._view(rid,True)
        return self._readback(rid,True)

    def _finish(self,rid,data):
        ref,host = data['account_ref'],data['host_account']
        require(re.fullmatch(r'telegram:[1-9][0-9]*',ref) and re.fullmatch(r'[0-9a-f-]{36}',host))
        credential = 'session-host:'+host
        if self.db.execute('SELECT 1 FROM provider_accounts WHERE id=? OR credential_ref=?',
                           (ref,credential)).fetchone() or self.db.execute(
                "SELECT 1 FROM account_links WHERE account=? AND reason='logout_pending'",(ref,)).fetchone():
            self._end(rid,'failed','account_in_use')
            return
        user = 'link_'+rid
        now = time.time()
        self.db.execute('''INSERT INTO users(id,username,password_salt,password_hash,password_iterations,
            role,created_at,updated_at,auth_kind) VALUES(?,?,?, ?,1,'user',?,?,'account_link')''',
            (user,user,secrets.token_bytes(16),secrets.token_bytes(32),now,now))
        self.db.execute("INSERT INTO provider_accounts VALUES(?,?,'telegram',?,1,1,?,1)",
                        (user,ref,data['display_name'],credential))
        self.db.execute("INSERT INTO channel_routes VALUES(?,'telegram',?)",(user,data.get('route_id','telegram')))
        self.db.execute("UPDATE account_links SET state='connected',account=?,name=?,premium=?,host_account=?,login=0 WHERE id=?",
                        (ref,data['display_name'],data.get('premium'),host,rid))


def handle(http,store,op,presented):
    def reply(status,body):
        http._reply(status,body,{'Cache-Control':'no-store'})
    try:
        secret = os.environ.get('USERIO_LINK_SECRET','')
        origin = os.environ.get('USERIO_LINK_ORIGIN','').rstrip('/')
        require(secret and origin.startswith('https://') and presented.startswith('Bearer '),403)
        def connector(action,rid,host_account):
            target = os.environ['USERIO_LINK_CONNECTOR_URL'].rstrip('/')+f'/links/{rid}/{action}'
            request = Request(target,json.dumps({'host_account':host_account}).encode(),
                              {'Authorization':'Bearer '+secret,'Content-Type':'application/json'})
            with urlopen(request,timeout=10) as response:
                return json.load(response)['status']
        links = Links(store,json.loads(os.environ.get('USERIO_LINK_KEYS','{}')),origin,connector)
        internal = op.startswith('internal/')
        if internal:
            require(hmac.compare_digest(presented.encode(),b'Bearer '+secret.encode()),403)
        require(0<int(http.headers.get('Content-Length','0'))<=(1048576 if internal else 8192))
        if internal:
            op = op.removeprefix('internal/')
            handle_op = links.browser if op in BROWSER_OPERATIONS else links.serve
            result = handle_op(op,http._json())
        else:
            result = links.product(store.authenticate_token(presented[7:]),op,http._json())
        reply(200,result)
    except Denied as error:
        reply(error.args[0],{'error':'account_link_denied'})
    except (ValueError,TypeError,KeyError):
        reply(400,{'error':'invalid_request'})
    except Exception:
        reply(503,{'error':'temporarily_unavailable'})
