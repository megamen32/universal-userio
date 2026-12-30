"""The profile of the account itself: read, changed, undone, and never changed twice."""
import base64
import hashlib
import json
import os
import socket
import subprocess
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.request import Request, urlopen

import pytest

from universal_userio.connector_contract import ConnectorRegistry, HttpConnector
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

ACCOUNT = 'telegram:123'
JPEG = b'\xff\xd8\xff\xe0' + b'synthetic' * 70_000
METHODS = ['send_message', 'get_messages', 'get_full_user', 'get_profile_photos', 'update_profile',
           'photos.uploadProfilePhoto', 'photos.deletePhotos']


class Host:
    """A session host with one account and its profile."""
    def __init__(self):
        self.me = dict(id=123, username='shop', first_name='Old', last_name='Name')
        self.about, self.photos, self.uploads = 'before', [900], {}
        self.done, self.calls, self.lose = {}, [], None
        self.methods, self.capabilities, self.total = METHODS, ['rpc'], 0

    def operation(self, method, args):
        self.calls.append(method)
        if method == 'get_full_user':
            assert args == {'user_id': None}
            return dict(full_user=dict(about=self.about), user=self.me, users=[self.me])
        if method == 'get_profile_photos':
            assert args == {'user_id': None, 'offset': 0, 'max_id': 0, 'limit': 1}
            return dict(count=len(self.photos), photos=[dict(id=n) for n in self.photos[:1]])
        if method == 'update_profile':
            assert set(args) == {'first_name', 'last_name', 'about'}
            self.me.update({k: args[k] for k in ('first_name', 'last_name') if args[k] is not None})
            self.about = self.about if args['about'] is None else args['about']
            return self.me
        if method == 'photos.uploadProfilePhoto':
            assert self.uploads.pop(args['upload_handle']) == JPEG
            self.photos.insert(0, 901)
            return dict(id=901)
        if method == 'photos.deletePhotos':
            gone = [n for n in args['ids'] if n in self.photos]
            self.photos = [n for n in self.photos if n not in gone]
            return dict(deleted=gone, not_deleted=[], missing=[])
        raise AssertionError(method)


def serve(host):
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def answer(self, value, status=200):
            self.send_response(status)
            self.end_headers()
            self.wfile.write(json.dumps(value).encode())

        def body(self):
            return self.rfile.read(int(self.headers.get('Content-Length', 0)))

        def do_GET(self):
            if 'operations:by-key' in self.path:
                key = self.path.split('key=')[1]
                return self.answer(dict(operation=host.done.get(key, dict(state='unknown'))))
            time.sleep(.05)
            self.answer(dict(events=[], gap=False))

        def do_PUT(self):
            data = self.body()
            handle = self.path.rsplit('/', 1)[1]
            kept = host.uploads[handle]
            assert self.headers['Content-Range'] == f'bytes {len(kept)}-{len(kept) + len(data) - 1}/{host.total}'
            assert self.headers['X-Chunk-Sha256'] == 'sha256:' + hashlib.sha256(data).hexdigest()
            assert len(data) <= 512 * 1024
            host.uploads[handle] = kept + data
            self.answer({})

        def do_POST(self):
            body = json.loads(self.body())
            if self.path.endswith('/grants'):
                return self.answer(dict(account_handle='g', grant_epoch=1, expires_at='2099-01-01T00:00:00Z',
                                        methods=host.methods, capabilities=host.capabilities))
            if self.path.endswith('/uploads'):
                assert set(body) == {'account_handle', 'grant_epoch', 'total_bytes', 'sha256'}
                host.uploads['h' * 40], host.total = b'', body['total_bytes']
                return self.answer(dict(upload_handle='h' * 40, chunk_size=512 * 1024), 201)
            if self.path.endswith('/complete'):
                return self.answer({})
            done = dict(state='succeeded', result=host.operation(body['method'], body['arguments']))
            if 'operation_key' in body:
                host.done[body['operation_key']] = done
            if host.lose == body['method']:
                host.lose = None
                return self.connection.close()
            self.answer(done)

    server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


@pytest.fixture
def world(tmp_path):
    host = Host()
    server = serve(host)
    base = f'http://127.0.0.1:{server.server_port}'
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        port = sock.getsockname()[1]
    for name in ('HOST_TOKEN_FILE', 'INBOUND_TOKEN_FILE', 'CONNECTOR_TOKEN_FILE'):
        (tmp_path / name).write_text(name)
    env = dict(os.environ, HOST_URL=base, HOST_ACCOUNT='fixture', ACCOUNT_REF=ACCOUNT, USERIO_URL=base,
               PORT=str(port), CLAIMS=str(tmp_path / 'claims'),
               **{n: str(tmp_path / n) for n in ('HOST_TOKEN_FILE', 'INBOUND_TOKEN_FILE', 'CONNECTOR_TOKEN_FILE')})
    proc = subprocess.Popen(['target/debug/telegram-session-host'], env=env)
    for _ in range(100):
        try:
            urlopen(Request(f'http://127.0.0.1:{port}/v1/capabilities',
                            headers={'Authorization': 'Bearer CONNECTOR_TOKEN_FILE'}), timeout=1)
            break
        except OSError:
            time.sleep(.05)
    store = SQLiteUserIOStore(tmp_path / 'mcp.db')
    store.register_account(account_id=ACCOUNT, provider='telegram', display_name='test',
                           can_read=True, can_reply=True, credential_ref='fixture')
    service = UserIOService(store, None, None)
    service.connector_registry = ConnectorRegistry({(store.owner().user_id, ACCOUNT): [
        HttpConnector(f'http://127.0.0.1:{port}', token='CONNECTOR_TOKEN_FILE')]})
    surface = UserIOMcpSurface(store, service)

    def call(tool, operation, **data):
        return surface.dispatch(f'userio.messenger.{tool}', dict(account_ref=ACCOUNT, operation=operation, **data))
    yield host, call
    proc.kill()
    proc.wait()
    server.shutdown()
    server.server_close()


def photo(data=JPEG):
    return dict(data_base64=base64.b64encode(data).decode(), sha256=hashlib.sha256(data).hexdigest())


def test_a_profile_is_changed_once_and_can_be_put_back(world):
    host, call = world
    assert call('account_read', 'flags')['flags']['set_profile']
    assert call('account_read', 'own_profile')['result'] == {'profile': {
        'display_name': 'Old Name', 'about': 'before', 'username': 'shop', 'photo_ref': '900',
        'limits': {'display_name': 64, 'about': 70}}}
    change = dict(request_id='brand-1-aaaaaaaaaa', confirm=True, display_name='Ромашка', about='Цветы', photo=photo())
    first = call('account_write', 'set_profile', **change)['result']
    assert first['photo_ref'] == '901'
    assert first['profile'] | {'limits': None} == {
        'display_name': 'Ромашка', 'about': 'Цветы', 'username': 'shop', 'photo_ref': '901', 'limits': None}
    assert call('account_write', 'set_profile', **change)['result'] == first
    assert host.calls.count('photos.uploadProfilePhoto') == host.calls.count('update_profile') == 1
    back = call('account_write', 'set_profile', request_id='brand-1-bbbbbbbbbb', confirm=True,
                display_name='Old Name', about='', remove_photo_ref='901')['result']['profile']
    assert (back['display_name'], back['about'], back['photo_ref']) == ('Old Name', '', '900')


def test_a_lost_answer_does_not_upload_a_second_photo(world):
    host, call = world
    host.lose = 'photos.uploadProfilePhoto'
    change = dict(request_id='brand-2-aaaaaaaaaa', confirm=True, photo=photo())
    assert not call('account_write', 'set_profile', **change)['ok']
    assert call('account_write', 'set_profile', **change)['result']['photo_ref'] == '901'
    assert host.photos == [901, 900] and 'update_profile' not in host.calls


@pytest.mark.parametrize('bad', [
    {}, {'display_name': ' '}, {'display_name': 'я' * 65}, {'about': 'я' * 71},
    {'photo': photo(b'GIF89a')}, {'photo': photo() | {'sha256': '0' * 64}},
    {'display_name': 'Ромашка', 'remove_photo_ref': 'x'}])
def test_a_wrong_change_reaches_nobody(world, bad):
    host, call = world
    assert not call('account_write', 'set_profile', request_id='brand-3-aaaaaaaaaa', confirm=True, **bad)['ok']
    assert not {'update_profile', 'photos.uploadProfilePhoto', 'photos.deletePhotos'} & set(host.calls)


def test_a_change_needs_a_confirmation(world):
    host, call = world
    assert not call('account_write', 'set_profile', request_id='brand-4-aaaaaaaaaa', confirm=False, display_name='Х')['ok']
    assert host.calls == []
