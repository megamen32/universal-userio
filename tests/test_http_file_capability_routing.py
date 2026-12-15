"""Offline public HTTP action routing with a synthetic trusted provider."""
import base64
import hashlib
import json
import threading
from http.server import ThreadingHTTPServer
from urllib.request import Request, urlopen
from urllib.error import HTTPError
import pytest

from universal_userio.contracts import InboxMessage
from universal_userio.http_api import handler
from universal_userio.messenger import Messenger
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


def test_http_uploaded_file_uses_supported_account_capability(tmp_path):
    store = SQLiteUserIOStore(tmp_path / 'state.sqlite')
    owner, token = store.create_user('fixture-user', 'fixture-password')
    account, peer, source = 'fixture:account', '42', 'fixture-source'
    store.register_account(account_id=account, provider='fixture', display_name='fixture',
                           can_read=True, can_reply=True, credential_ref='fixture', user_id=owner.user_id)
    service = UserIOService(store, None, None)
    store.bind_channel_route(user_id=owner.user_id, source='fixture', route_id='fixture')
    chat, _ = service.receive(InboxMessage('fixture', source, 'peer', 'hello', 1, peer_id=peer),
                              route_id='fixture', account_ref=account, user_id=owner.user_id)
    effects = []
    class Provider:
        account_ref = account
        authorized_user = owner.user_id
        operations = frozenset({'file', 'file_upload'})
        def execute(self, envelope):
            from universal_userio.messenger_uploads import MessengerUploads
            data = MessengerUploads(store, owner.user_id).data(envelope)
            effects.append((envelope['peer_id'], data))
            return {'account_ref': account, 'peer_id': peer, 'receipt': 'fixture', 'provider_message_id': '78'}
    service.messenger_providers[account] = Provider()
    api = Messenger(store, service, owner)
    data = b'disposable fixture'
    staged = api.upload(account, chat, source, filename='fixture.txt', mime_type='text/plain',
                        data_base64=base64.b64encode(data).decode(), sha256=hashlib.sha256(data).hexdigest(),
                        request_id='fixture-stage-file-0001')
    server = ThreadingHTTPServer(('127.0.0.1', 0), handler(service, token='service-token'))
    thread = threading.Thread(target=server.serve_forever, daemon=True); thread.start()
    try:
        body = {'upload_id': staged['upload_id'], 'source_message_id': source,
                'body': 'fixture', 'request_id': 'fixture-send-file-0001'}
        req = Request(f'http://127.0.0.1:{server.server_port}/v1/conversations/{chat}/send',
                      data=json.dumps(body).encode(), headers={'Authorization': 'Bearer ' + token,
                      'Content-Type': 'application/json'})
        with pytest.raises(HTTPError) as error:
            urlopen(req, timeout=3)
        assert error.value.code == 400
        assert not effects
    finally:
        server.shutdown(); thread.join(); server.server_close(); store.close()


def test_http_file_route_consults_trusted_send_mode(tmp_path):
    store = SQLiteUserIOStore(tmp_path / 'state.sqlite')
    owner, token = store.create_user('fixture-user', 'fixture-password')
    account, peer = 'telegram:fixture', '42'
    source = account + '|' + peer + ':77'
    store.register_account(account_id=account, provider='telegram', display_name='fixture',
                           can_read=True, can_reply=True, credential_ref='telegram-qr:fixture', user_id=owner.user_id)
    service = UserIOService(store, None, None)
    store.bind_channel_route(user_id=owner.user_id, source='telegram', route_id='telegram')
    chat, _ = service.receive(InboxMessage('telegram', source, 'peer', 'hello', 1, peer_id=peer),
                              route_id='telegram', account_ref=account, user_id=owner.user_id)
    effects = []
    class Provider:
        account_ref = account
        authorized_user = owner.user_id
        operations = frozenset({'file', 'file_upload'})
        def execute(self, envelope):
            from universal_userio.messenger_uploads import MessengerUploads
            data = MessengerUploads(store, owner.user_id).data(envelope)
            effects.append((envelope['peer_id'], data))
            return {'account_ref': account, 'peer_id': peer, 'receipt': 'fixture', 'provider_message_id': '78'}
    service.messenger_providers[account] = Provider()
    api = Messenger(store, service, owner)
    data = b'disposable fixture'
    staged = api.upload(account, chat, source, filename='fixture.txt', mime_type='text/plain',
                        data_base64=base64.b64encode(data).decode(), sha256=hashlib.sha256(data).hexdigest(),
                        request_id='fixture-stage-file-0001')
    probes = []
    if hasattr(service.connector_registry, 'http_file_send_mode'):
        original = service.connector_registry.http_file_send_mode
        def mode(*args):
            probes.append(args[1])
            return original(*args)
        service.connector_registry.http_file_send_mode = mode
    server = ThreadingHTTPServer(('127.0.0.1', 0), handler(service, token='service-token'))
    thread = threading.Thread(target=server.serve_forever, daemon=True); thread.start()
    try:
        body = {'upload_id': staged['upload_id'], 'source_message_id': source,
                'body': 'fixture', 'request_id': 'fixture-send-file-0001'}
        req = Request(f'http://127.0.0.1:{server.server_port}/v1/conversations/{chat}/send',
                      data=json.dumps(body).encode(), headers={'Authorization': 'Bearer ' + token,
                      'Content-Type': 'application/json'})
        with urlopen(req, timeout=3) as response:
            assert json.load(response)['status'] == 'accepted'
        assert effects == [(peer, data)]
        assert probes == [account]
    finally:
        server.shutdown(); thread.join(); server.server_close(); store.close()


@pytest.mark.parametrize('registration', ['refusal', 'history'])
def test_http_file_explicit_registration_never_falls_back(tmp_path, registration):
    from universal_userio.connector_contract import ConnectorRegistry

    store = SQLiteUserIOStore(tmp_path / 'state.sqlite')
    owner, token = store.create_user('fixture-user', 'fixture-password')
    account, peer = 'telegram:fixture', '42'
    source = account + '|' + peer + ':77'
    store.register_account(account_id=account, provider='telegram', display_name='fixture',
                           can_read=True, can_reply=True, credential_ref='telegram-qr:fixture', user_id=owner.user_id)
    service = UserIOService(store, None, None)
    store.bind_channel_route(user_id=owner.user_id, source='telegram', route_id='telegram')
    chat, _ = service.receive(InboxMessage('telegram', source, 'peer', 'hello', 1, peer_id=peer),
                              route_id='telegram', account_ref=account, user_id=owner.user_id)
    local_effects, connector_calls = [], []
    class Provider:
        account_ref = account
        authorized_user = owner.user_id
        operations = frozenset({'file', 'file_upload'})
        def execute(self, envelope):
            local_effects.append(envelope)
            raise AssertionError('registered connector must not fall back')
    service.messenger_providers[account] = Provider()
    api = Messenger(store, service, owner)
    data = b'disposable fixture'
    staged = api.upload(account, chat, source, filename='fixture.txt', mime_type='text/plain',
                        data_base64=base64.b64encode(data).decode(), sha256=hashlib.sha256(data).hexdigest(),
                        request_id='fixture-stage-file-0001')
    class Connector:
        def capabilities(self):
            return ['file', 'file_upload'] if registration == 'refusal' else ['history']
        def execute(self, request):
            connector_calls.append(request)
            return {'version': 1, 'request_id': request['request_id'], 'ok': False,
                    'error': {'code': 'forbidden', 'effect': 'none'}}
    old = service.connector_registry
    registry = ConnectorRegistry({(owner.user_id, account): [Connector()]})
    registry.http_file_send_policies = old.http_file_send_policies
    service.connector_registry = registry
    server = ThreadingHTTPServer(('127.0.0.1', 0), handler(service, token='service-token'))
    thread = threading.Thread(target=server.serve_forever, daemon=True); thread.start()
    try:
        body = {'upload_id': staged['upload_id'], 'source_message_id': source,
                'body': 'fixture', 'request_id': 'fixture-send-file-0001'}
        req = Request(f'http://127.0.0.1:{server.server_port}/v1/conversations/{chat}/send',
                      data=json.dumps(body).encode(), headers={'Authorization': 'Bearer ' + token,
                      'Content-Type': 'application/json'})
        with pytest.raises(HTTPError) as error:
            urlopen(req, timeout=3)
        assert error.value.code == (502 if registration == 'refusal' else 409)
        assert json.loads(error.value.read()).get('error')
        assert not local_effects
        assert [call['operation'] for call in connector_calls] == (['file'] if registration == 'refusal' else [])
    finally:
        server.shutdown(); thread.join(); server.server_close(); store.close()
