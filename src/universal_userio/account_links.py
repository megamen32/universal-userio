"""Account consent at the existing HTTP, SQLite and messenger boundaries."""
import hmac
import json
import os
import re
import secrets
import time
from dataclasses import replace
from urllib.parse import urlsplit
from urllib.request import Request, urlopen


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
    with store._lock:
        return store._connection.execute(
            "SELECT id,account FROM account_links WHERE token=? AND state='connected'", (token,)).fetchall()


def linked_principal(store, principal, operation, args):
    if operation not in LINK_OPERATIONS or args.get('operation') == 'set_profile':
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
                out.update(link=self.origin+'/telegram-qr/link/#'+r['ticket'])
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
                confirmed = self.connector('logout',rid)=='revoked'
            except OSError:
                confirmed = False
            if confirmed:
                with self.store._lock, self.db:
                    self._end(rid,'disconnected','revoked')
        elif row['state']=='connected':
            try:
                status = self.connector('probe', rid)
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

    def browser(self,op,data):
        if op in {'restore','session-ended'}:
            with self.store._lock, self.db:
                rid = data['request_id']
                row = self._row(rid)
                require(not row['slot'] or row['slot']==data['slot'],403)
                if op=='session-ended':
                    self._transition(rid,'ended')
                return self._view(rid,True)
        browser = data['browser']
        require(re.fullmatch('[0-9a-f]{64}',browser))
        with self.store._lock, self.db:
            if op in {'consent','finish','fail','cancel','revoke','ended'}:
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
            if op in {'consent','finish','fail'}:
                self._key(r['token'])
                require(r['state']=='awaiting_person',409)
                if op=='consent':
                    self.db.execute('UPDATE account_links SET consent=1 WHERE id=?',(rid,))
                else:
                    require(r['consent'],403)
                    if op=='fail': self._end(rid,'failed',data.get('reason') if data.get('reason')=='account_in_use' else 'login_failed')
                    else: self._finish(rid,data)
            else:
                self._transition(rid,op)
            if op!='revoke' and not (op=='status' and (r['state']=='connected' or r['reason']=='logout_pending')):
                return self._view(rid,True)
        return self._readback(rid,True)

    def _finish(self,rid,data):
        ref,slot = data['account_ref'],data['slot']
        require(re.fullmatch(r'telegram:[1-9][0-9]*',ref) and re.fullmatch(r'account-[0-9]+',slot))
        self.db.execute('UPDATE account_links SET consent=1 WHERE id=?',(rid,))
        if self.db.execute('SELECT 1 FROM provider_accounts WHERE id=? OR credential_ref=?',
                           (ref,'telegram-qr:'+slot)).fetchone() or self.db.execute(
                "SELECT 1 FROM account_links WHERE account=? AND reason='logout_pending'",(ref,)).fetchone():
            self._end(rid,'failed','account_in_use')
            return
        user = 'link_'+rid
        now = time.time()
        self.db.execute('''INSERT INTO users(id,username,password_salt,password_hash,password_iterations,
            role,created_at,updated_at,auth_kind) VALUES(?,?,?, ?,1,'user',?,?,'account_link')''',
            (user,user,secrets.token_bytes(16),secrets.token_bytes(32),now,now))
        self.db.execute("INSERT INTO provider_accounts VALUES(?,?,'telegram',?,1,1,?,1)",
                        (user,ref,data['display_name'],'telegram-qr:'+slot))
        self.db.execute("INSERT INTO channel_routes VALUES(?,'telegram',?)",(user,data.get('route_id','telegram')))
        self.db.execute("UPDATE account_links SET state='connected',account=?,name=?,premium=?,slot=? WHERE id=?",
                        (ref,data['display_name'],data.get('premium'),slot,rid))


def handle(http,store,op,presented):
    def reply(status,body):
        http._reply(status,body,{'Cache-Control':'no-store'})
    try:
        secret = os.environ.get('USERIO_LINK_SECRET','')
        origin = os.environ.get('USERIO_LINK_ORIGIN','').rstrip('/')
        require(secret and origin.startswith('https://') and presented.startswith('Bearer '),403)
        def connector(action,rid):
            target = os.environ['USERIO_TELEGRAM_QR_URL'].rstrip('/')+'/link/internal/'+action
            request = Request(target,json.dumps({'request_id':rid}).encode(),
                              {'Authorization':'Bearer '+secret,'Content-Type':'application/json'})
            with urlopen(request,timeout=10) as response:
                return json.load(response)['status']
        links = Links(store,json.loads(os.environ.get('USERIO_LINK_KEYS','{}')),origin,connector)
        require(0<int(http.headers.get('Content-Length','0'))<=8192)
        if op.startswith('internal/'):
            require(hmac.compare_digest(presented,'Bearer '+secret),403)
            result = links.browser(op[9:],http._json())
        else:
            result = links.product(store.authenticate_token(presented[7:]),op,http._json())
        reply(200,result)
    except Denied as error:
        reply(error.args[0],{'error':'account_link_denied'})
    except (ValueError,TypeError,KeyError):
        reply(400,{'error':'invalid_request'})
    except Exception:
        reply(503,{'error':'temporarily_unavailable'})
