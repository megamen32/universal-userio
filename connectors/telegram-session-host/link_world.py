"""Synthetic services around the real connector: UserIO, a login service, a session host.

Both fakes answer in the shapes of their HTTP contract. Nothing here knows Telegram.
"""
import json
import os
import re
import secrets
import socket
import subprocess
import sys
import threading
import time
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from types import SimpleNamespace
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from universal_userio.http_api import handler
from universal_userio.mcp_dispatch import UserIOToolDispatcher
from universal_userio.personal_tokens import PersonalTokens
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

RETURN = 'https://example.invalid/return'
SECRETS = ('fixture-correct', 'fixture-wrong', 'tg://', 'data:image', 'credential_ref')
LOGIN_TOKEN, HOST_TOKEN = 'login-token-' * 4, 'host-token-' * 4


class Quiet(ThreadingHTTPServer):
    def handle_error(self, request, client_address):
        if not isinstance(sys.exception(), OSError):  # the connector was killed
            super().handle_error(request, client_address)


def serve(answer, token):
    """One JSON service; `answer(method, path, body)` returns a status and a value."""
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def handle_any(self):
            body = json.loads(self.rfile.read(int(self.headers.get('Content-Length') or 0)) or '{}')
            status, value = 401, dict(error='unauthorized')
            if self.headers.get('Authorization') == 'Bearer ' + token:
                status, value = answer(self.command, self.path, body)
            self.send_response(status)
            self.end_headers()
            self.wfile.write(json.dumps(value).encode())

        do_GET = do_POST = do_DELETE = handle_any

    server = Quiet(('127.0.0.1', 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server, f'http://127.0.0.1:{server.server_port}'


class LoginService:
    """`tsh-login`. The test plays the person: `scan` and `connect`."""
    def __init__(self, host):
        self.host, self.logins, self.accounts, self.calls = host, {}, {}, []
        self.down, self.hold_logout = False, False

    def answer(self, method, path, body):
        if self.down:
            return 503, {}
        _, _, _, kind, *rest = path.split('/')
        if kind == 'logins' and not rest:
            login = self.logins.get(body['request_key'])
            if not login:
                self.calls.append('start')
                login = self.logins[body['request_key']] = dict(login_id=str(uuid.uuid4()), state='starting')
            else:
                self.calls.append('read')
            return 200, login
        if kind == 'logins':
            login = next(row for row in self.logins.values() if row['login_id'] == rest[0])
            if rest[1:] == ['password']:
                if login['state'] not in ('password_needed', 'password_wrong'):
                    return 409, dict(error='not_waiting_for_password')
                if body['password'] != 'fixture-correct':
                    login.update(state='password_wrong', hint=None)
                else:
                    self.connect(login, login.pop('person'))
            elif rest[1:] == ['cancel'] and login['state'] not in ('connected', 'failed'):
                login.clear() or login.update(login_id=rest[0], state='cancelled')
            return 200, login
        account, verb = rest
        if account not in self.accounts:
            return 404, dict(error='account_not_found')
        if verb == 'authorization':
            return 200, dict(state=self.accounts[account])
        self.calls.append('logout')
        self.host.leave(account)
        if self.hold_logout:
            return 200, dict(state='pending')
        self.accounts[account] = 'ended'
        return 200, dict(state='logged_out')

    def connect(self, login, person):
        login_id, account = login['login_id'], str(uuid.uuid4())
        login.clear()
        login.update(login_id=login_id, state='connected', account_id=account, telegram_user_id=person,
                     display_name=f'Person {person}', username=None, premium=True)
        self.accounts[account] = 'active'
        self.host.accounts[account] = HostAccount(person)


class HostAccount:
    def __init__(self, person):
        self.person, self.events, self.cursor, self.grants = person, [], 0, []
        self.known, self.sent, self.done, self.broken = set(), [], {}, False

    def incoming(self, text, peer=42, **more):
        n = len(self.events) + 1
        message = dict(type='message', id=100 + n, date='2026-12-26T02:00:00Z', message=text, peer_id=peer,
                       sender_id=peer, outgoing=False, media=None)
        self.events.append(dict(cursor=str(n), event_type='new_message', message=message | more))


class SessionHost:
    methods = ['send_message', 'get_messages', 'get_entity', 'search_chats', 'join_channel', 'forward_messages',
               'delete_messages', 'get_full_user', 'get_profile_photos', 'update_profile',
               'photos.uploadProfilePhoto', 'photos.deletePhotos', 'events.subscribe']
    people = {'stranger': 777}

    def __init__(self):
        self.accounts, self.calls = {}, []

    def leave(self, account):
        self.accounts.pop(account, None)

    def of(self, handle):
        account = self.accounts.get(handle.rsplit('.', 1)[0])
        return account if account and handle in account.grants else None

    def answer(self, method, path, body):
        path, _, query = path.removeprefix('/v1/cloud/').partition('?')
        args = dict(part.split('=') for part in query.split('&') if part)
        if path == 'grants':
            account = self.accounts.get(body['account_id'])
            if not account or account.broken:
                return 503, dict(code='cloud_runtime_unavailable')
            handle = f"{body['account_id']}.{len(account.grants)}"
            account.grants.append(handle)
            return 200, dict(account_handle=handle, grant_epoch=1, expires_at='2099-01-01T00:00:00Z',
                             methods=self.methods, capabilities=['rpc', 'events'])
        if method == 'DELETE':
            account = self.of(path.removeprefix('grants/'))
            self.calls.append(path)
            if account:
                account.grants.remove(path.removeprefix('grants/'))
            return 200, dict(revoked=True)
        account = self.of(body.get('account_handle') or args.get('account_handle') or args.get('account') or '')
        if not account:
            return 403, dict(code='stale_grant')
        if account.broken:
            return 500, dict(code='broken')
        if path == 'events':
            page = account.events[account.cursor:]
            if not page:
                time.sleep(.05)
            return 200, dict(events=page, gap=False)
        if path == 'events/ack':
            account.cursor = int(body['cursor'])
            return 200, dict(cursor=body['cursor'], acknowledged=True)
        if path == 'operations:by-key':
            result = account.done.get(args['key'])
            return 200, dict(operation=result and dict(state='succeeded', result=result), state='not_admitted')
        return 202, self.operation(account, body['method'], body['arguments'], body.get('operation_key'))

    def operation(self, account, method, args, key):
        def done(result):
            if key:
                account.done[key] = result
            return dict(operation_id='op', state='succeeded', result=result)
        entity = str(args.get('entity', ''))
        if method == 'get_entity' and entity.startswith('@'):
            person = self.people.get(entity[1:])
            if person is None:
                return dict(operation_id='op', state='failed', error=dict(code='chat_not_found'))
            account.known.add(person)
            return done(dict(type='entity', id=person, username=entity[1:], kind='user', peer_type='user'))
        if method == 'search_chats':
            return done([dict(type='entity', id=22, title='Public', group=True, member=True)])
        assert re.fullmatch(r'-?\d+', entity), (method, args)
        # Like the real one: a bare number means nothing until this account has seen the person.
        if int(entity) > 0 and int(entity) not in account.known | {row['message']['peer_id'] for row in account.events}:
            return dict(operation_id='op', state='failed', error=dict(code='chat_not_found'))
        if method == 'send_message':
            account.sent.append((int(entity), args['message']))
            return done(dict(id=500 + len(account.sent), peer_id=int(entity)))
        if method == 'get_messages':
            rows = [row['message'] for row in account.events if str(row['message']['peer_id']) == entity]
            before = args.get('offset_id') or 10**9
            return done([row for row in reversed(rows) if row['id'] < before][:args.get('limit', 100)])
        raise AssertionError(method)


class World(SimpleNamespace):
    def product(self, op, body, key=None):
        request = Request(self.userio + '/v1/account-links/' + op, json.dumps(body).encode(),
                          {'Authorization': 'Bearer ' + (key or self.key)['token'], 'Content-Type': 'application/json'})
        with urlopen(request, timeout=12) as response:
            raw = response.read().decode()
        assert not any(marker in raw for marker in (*SECRETS, 'password', 'cookie'))
        return json.loads(raw)

    def start(self, attempt='attempt'):
        return self.product('start', dict(product_id='opaque', idempotency_key=attempt, return_url=RETURN))

    def post(self, op, body, cookie='', **headers):
        request = Request(self.origin + '/account-link/' + op, json.dumps(body).encode(),
                          {'Origin': self.origin, 'Content-Type': 'application/json', 'Cookie': cookie} | headers)
        with urlopen(request, timeout=20) as response:
            return json.load(response), response.headers.get('Set-Cookie', '').split(';')[0]

    def open(self, attempt='attempt'):
        """A page that has claimed its link and given consent."""
        first = self.start(attempt)
        rid = dict(request_id=first['request_id'])
        view, cookie = self.post('claim', dict(ticket=first['link'].split('#')[1]))
        assert not view['consent']
        self.post('consent', rid, cookie)
        return rid, cookie, self.logins.logins[rid['request_id']]

    def connect(self, attempt, person):
        """A connected link and its account at the host; nothing but the person's scan is shortcut."""
        rid, cookie, login = self.open(attempt)
        self.logins.connect(login, person)
        self.until(lambda: self.product('read', rid)['state'] == 'connected')
        return SimpleNamespace(rid=rid, cookie=cookie, ref=f'telegram:{person}', user='link_' + rid['request_id'],
                               host=self.host.accounts[login['account_id']], uuid=login['account_id'])

    def call(self, tool, key=None, **args):
        principal = self.store.authenticate_token((key or self.key)['token'])
        result = UserIOToolDispatcher(self.store, self.service).dispatch('userio.' + tool, args, principal=principal)
        assert not any(marker in str(result) for marker in SECRETS)
        return result

    def read(self, link, operation, **args):
        return self.call('messenger.account_read', account_ref=link.ref, operation=operation, **args)

    @staticmethod
    def until(check, seconds=15):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            if value := check():
                return value
            time.sleep(.05)
        raise AssertionError('timed out')

    def refused(self, *args, **kwargs):
        try:
            self.post(*args, **kwargs)
        except HTTPError as error:
            return error.code
        return None

    def launch(self):
        self.child = subprocess.Popen(['target/debug/telegram-session-host'], env=self.env, stderr=self.log)

    def child_dir(self):
        return Path(self.env['CLAIMS'])

    def stop(self):
        self.child.kill()
        self.child.wait()


def running(tmp_path, monkeypatch, scope='scoped_messenger'):
    store = SQLiteUserIOStore(tmp_path / 'test.sqlite')
    owner, _ = store.create_user('fixture', secrets.token_hex(16))
    store.register_account(user_id=owner.user_id, account_id='telegram:1', provider='telegram',
                           display_name='Fixture', can_read=True, can_reply=True, credential_ref='fixture')
    def key(name):
        rights = (dict(grants=[dict(account_ref='telegram:1', access='read_only', chats=None)])
                  if scope == 'scoped_messenger' else dict(account_refs=['telegram:1']))
        return PersonalTokens(store).create(owner.user_id, name, scope=scope, **rights)
    product, other = key('Test'), key('Other')
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        port = sock.getsockname()[1]
    origin = f'http://127.0.0.1:{port}'
    secret = secrets.token_hex(32)
    monkeypatch.setenv('USERIO_LINK_SECRET', secret)
    monkeypatch.setenv('USERIO_LINK_KEYS', json.dumps({product['id']: dict(name='Example', returns=[RETURN])}))
    monkeypatch.setenv('USERIO_LINK_ORIGIN', origin.replace('http:', 'https:'))
    monkeypatch.setenv('USERIO_LINK_CONNECTOR_URL', origin)
    service = UserIOService(store, object(), object())
    core = ThreadingHTTPServer(('127.0.0.1', 0), handler(service, token=secrets.token_hex(32)))
    threading.Thread(target=core.serve_forever, daemon=True).start()
    userio = f'http://127.0.0.1:{core.server_port}'
    host = SessionHost()
    logins = LoginService(host)
    host_server, host_url = serve(host.answer, HOST_TOKEN)
    login_server, login_url = serve(logins.answer, LOGIN_TOKEN)
    env = dict(PATH=os.environ['PATH'], PORT=str(port), HOST_URL=host_url, LOGIN_URL=login_url, USERIO_URL=userio,
               LINK_ORIGIN=origin, CLAIMS=str(tmp_path / 'links'))
    for name, value in dict(HOST_TOKEN_FILE=HOST_TOKEN, LOGIN_TOKEN_FILE=LOGIN_TOKEN, LINK_SECRET_FILE=secret).items():
        (tmp_path / name).write_text(value)
        env[name] = str(tmp_path / name)
    with open(tmp_path / 'log', 'w+') as log:
        world = World(store=store, service=service, userio=userio, origin=origin, host=host, logins=logins,
                      key=product, other=other, env=env, log=log, secret=secret, owner=owner)
        world.launch()
        try:
            world.until(lambda: world.refused('status', {}) == 403 if answers(origin) else False)
            yield world
        finally:
            world.stop()
            for server in (core, host_server, login_server):
                server.shutdown()
                server.server_close()
        log.seek(0)
        written = log.read()
        assert not any(marker in written for marker in (*SECRETS, secret, LOGIN_TOKEN, HOST_TOKEN)), written


def answers(origin):
    try:
        urlopen(origin + '/account-link/', timeout=2).close()
    except OSError:
        return False
    return True
