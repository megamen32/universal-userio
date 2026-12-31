"""The connector in assigned mode between UserIO, a fake broker and a fake session host.

Both fakes answer in the shapes of their HTTP contract. Nothing here knows Telegram.
"""
import json
import os
import secrets
import socket
import threading
import uuid
from http.server import ThreadingHTTPServer
from urllib.error import HTTPError
from urllib.request import urlopen

from link_world import HOST_TOKEN, SECRETS, HostAccount, SessionHost, World, serve
from universal_userio.http_api import handler
from universal_userio.personal_tokens import PersonalTokens
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

BROKER_TOKEN = 'broker-token-' * 4
CONSUMER = 'autogram'
NOBODY = '00000000-0000-4000-8000-000000000000'


class Host(SessionHost):
    """The session host that also says who an account is."""
    methods = SessionHost.methods + ['get_me']

    def operation(self, account, method, args, key):
        if method == 'get_me':
            return dict(operation_id='op', state='succeeded',
                        result=dict(id=account.person, first_name=f'Person {account.person}', username=None))
        return super().operation(account, method, args, key)


class Broker:
    """The broker's list of the consumer's active accounts: a bare array, as the real one answers."""
    def __init__(self, host):
        self.host, self.accounts, self.calls = host, {}, []

    def assign(self, person, broken=False):
        account = str(uuid.uuid4())
        self.host.accounts[account] = HostAccount(person)
        self.host.accounts[account].broken = broken
        self.accounts[account] = person
        return account

    def answer(self, method, path, body):
        self.calls.append(path)
        assert 'platform=telegram' in path and 'status=active' in path and 'consumer=' + CONSUMER in path, path
        return 200, [dict(id=account, platform='telegram', external_id=str(person), status='active', consumer=CONSUMER)
                     for account, person in self.accounts.items()]


def up(origin):
    """True while nothing answers at the connector's port."""
    try:
        urlopen(f'{origin}/assigned/{NOBODY}/v1/capabilities', timeout=2)
    except HTTPError as error:
        return error.code != 404
    except OSError:
        return True
    return True


def running(tmp_path, monkeypatch):
    store = SQLiteUserIOStore(tmp_path / 'test.sqlite')
    owner, _ = store.create_user('fixture', secrets.token_hex(16))
    store.register_account(user_id=owner.user_id, account_id='telegram:1', provider='telegram',
                           display_name='Fixture', can_read=True, can_reply=True, credential_ref='fixture')
    def key(name):
        grants = [dict(account_ref='telegram:1', access='read_only', chats=None)]
        return PersonalTokens(store).create(owner.user_id, name, scope='scoped_messenger', grants=grants)
    product, other = key('Autogram'), key('Other')
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        port = sock.getsockname()[1]
    origin = f'http://127.0.0.1:{port}'
    secret = secrets.token_hex(32)
    monkeypatch.setenv('USERIO_ASSIGNED_SECRET', secret)
    monkeypatch.setenv('USERIO_ASSIGNED_KEYS', json.dumps({product['id']: dict(consumer=CONSUMER)}))
    monkeypatch.setenv('USERIO_ASSIGNED_CONNECTOR_URL', origin)
    service = UserIOService(store, object(), object())
    core = ThreadingHTTPServer(('127.0.0.1', 0), handler(service, token=secrets.token_hex(32)))
    threading.Thread(target=core.serve_forever, daemon=True).start()
    userio = f'http://127.0.0.1:{core.server_port}'
    host = Host()
    broker = Broker(host)
    host_server, host_url = serve(host.answer, HOST_TOKEN)
    broker_server, broker_url = serve(broker.answer, BROKER_TOKEN)
    env = dict(PATH=os.environ['PATH'], PORT=str(port), HOST_URL=host_url, USERIO_URL=userio,
               CLAIMS=str(tmp_path / 'assigned'), BROKER_CONSUMER=CONSUMER, BROKER_URL=broker_url)
    for name, value in dict(HOST_TOKEN_FILE=HOST_TOKEN, BROKER_TOKEN_FILE=BROKER_TOKEN,
                            ASSIGNED_SECRET_FILE=secret).items():
        (tmp_path / name).write_text(value)
        env[name] = str(tmp_path / name)
    with open(tmp_path / 'log', 'w+') as log:
        world = World(store=store, service=service, userio=userio, origin=origin, host=host, broker=broker,
                      key=product, other=other, env=env, log=log, secret=secret, owner=owner)
        world.launch()
        try:
            world.until(lambda: not up(origin))
            yield world
        finally:
            world.stop()
            for server in (core, host_server, broker_server):
                server.shutdown()
                server.server_close()
        log.seek(0)
        written = log.read()
        assert not any(marker in written for marker in (*SECRETS, secret, HOST_TOKEN, BROKER_TOKEN)), written
