import base64
import hashlib
import json
import threading
from http.server import ThreadingHTTPServer
from urllib.request import Request, urlopen

import pytest

from universal_userio.contracts import InboxMessage
from universal_userio.http_api import handler
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


@pytest.fixture
def channel(tmp_path):
    store = SQLiteUserIOStore(tmp_path / 'db')
    service = UserIOService(store, None, None)
    store.register_account(account_id='custom', provider='unseen', display_name='Test',
                           can_read=True, can_reply=True, credential_ref='fixture')
    cid, _ = service.receive(InboxMessage('unseen', 'mid', 'Test', 'hello', 1, peer_id='peer'),
                             route_id='unseen', account_ref='custom')
    calls = []

    class Connector:
        def capabilities(self):
            return ['file_upload', 'file', 'schedule', 'media_send']

        def execute(self, request):
            calls.append(request)
            if request['operation'] == 'file':
                result = dict(account_ref='custom', peer_id='peer', receipt='sent-file', provider_message_id='file-123')
            else:
                status = 'scheduled' if request['operation'] == 'schedule' else 'sent'
                result = dict(status=status, peer_ref='peer', message_ref='123')
            return dict(version=1, request_id=request['request_id'], ok=True, effect='accepted', result=result)

    service.connector_registry.registrations[store.default_user_id, 'custom'] = [Connector()]
    return service, cid, calls


def attachment():
    return dict(filename='test.txt', mime_type='text/plain', data_base64=base64.b64encode(b'abc').decode(),
                sha256=hashlib.sha256(b'abc').hexdigest())


@pytest.mark.parametrize('binary', [True, False])
def test_unseen_channel_http_upload_and_send(channel, binary):
    service, cid, calls = channel
    from universal_userio.messenger import Messenger
    assert Messenger(service._store, service, service._store.owner()).capabilities('custom')['web_upload_mode'] == 'messenger'
    session = service._store.create_oauth_session(service._store.default_user_id)
    with ThreadingHTTPServer(('127.0.0.1', 0), handler(service, token='fixture')) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        def post(path, **data):
            url = f'http://127.0.0.1:{server.server_port}/v1/conversations/{cid}/{path}'
            headers = {'Cookie': f'userio_web_session={session}', 'Content-Type': 'application/json'}
            with urlopen(Request(url, json.dumps(dict(source_message_id='mid', **data)).encode(), headers)) as r:
                return json.load(r)
        try:
            if binary:
                headers = {'Cookie': f'userio_web_session={session}', 'Content-Type': 'application/octet-stream',
                           'X-UserIO-Mime-Type': 'text/plain', 'X-UserIO-Filename': 'test.txt',
                           'X-UserIO-Request-Id': 'custom-upload-0001', 'X-UserIO-Source-Message-Id': 'mid'}
                url = f'http://127.0.0.1:{server.server_port}/v1/conversations/{cid}/uploads'
                with urlopen(Request(url, b'abc', headers)) as r:
                    upload = json.load(r)
            else:
                upload = post('uploads', request_id='custom-upload-0001', **attachment())
            result = post('send', upload_id=upload['upload_id'], request_id='custom-delivery-0001', body='file')
            assert result['status'] == 'accepted'
            assert [r['operation'] for r in calls] == ['file']
            assert calls[0]['input']['upload_data_base64'] == 'YWJj'
        finally:
            server.shutdown()
            thread.join()


@pytest.mark.parametrize('operation', ['schedule', 'media_send'])
def test_unseen_channel_draft_capabilities(channel, operation):
    import time
    service, cid, calls = channel
    draft = service.prepare_manual_message(cid, body='test', request_id='custom-draft-0001', notify=False,
                                           media=[attachment()] if operation == 'media_send' else None)
    ids = [row[0] for row in service._store.draft_attachment_snapshot(draft.id, user_id=service._store.default_user_id)]
    when = int(time.time()) + 3600 if operation == 'schedule' else None
    for _ in range(2):
        service.approve(draft.id, schedule_date=when, expected_snapshot=dict(
            expected_text='test', expected_chat_id=cid, expected_attachments=ids))
    assert [r['operation'] for r in calls] == [operation]
    if when:
        assert service._store.draft_delivery_state(draft.id)['delivery_state'] == 'scheduled'


def test_missing_reply_capability_never_claims_or_falls_back(channel):
    service, cid, calls = channel
    draft = service.prepare_manual_message(cid, body='test', request_id='custom-draft-0002', notify=False)
    with pytest.raises(ValueError, match='unsupported_operation'):
        service.approve(draft.id)
    assert service._store.draft(draft.id).status == 'proposed'
    assert not calls


def test_ambiguous_file_and_schedule_are_not_advertised(channel):
    from universal_userio.messenger import Messenger
    service, cid, calls = channel
    store = service._store
    registry = service.connector_registry
    key = (store.default_user_id, 'custom')
    registry.registrations[key] *= 2
    caps = Messenger(store, service, store.owner()).capabilities('custom')['operations']
    assert not caps['file']['allowed']
    assert not caps.get('schedule', {}).get('allowed')
    with pytest.raises(ValueError):
        registry.http_file_send_mode(*key, store.conversation(cid))
    assert not calls


@pytest.mark.parametrize('source', ['max', 'vk'])
def test_registered_draft_upload_stays_available(channel, source):
    service, _, _ = channel
    registry = service.connector_registry
    key = service._store.default_user_id, 'custom'
    class Draft:
        def capabilities(self):
            return ['reply']
    registry.registrations[key] = [Draft()]
    assert registry.http_file_send_mode(*key, {'source': source}) == 'draft'


def test_local_dion_refresh_uses_account_connector(tmp_path, monkeypatch):
    from universal_userio import dion_chat
    from universal_userio.messenger import Messenger
    store = SQLiteUserIOStore(tmp_path / 'db')
    service = UserIOService(store, None, None)
    ref = 'dion:org:fixture'
    store.register_account(account_id=ref, provider='dion', display_name='Test',
                           can_read=True, can_reply=True, credential_ref='connector:fixture')
    cid, _ = service.receive(InboxMessage('dion', ref + '|room:m1', 'Test', 'hello', 1, peer_id='room'),
                             route_id='dion', account_ref=ref)
    class Client:
        def history(self, peer, *, after, limit):
            assert (peer, after, limit) == ('room', '', 10)
            return {'messages': []}
    monkeypatch.setattr(dion_chat, '_client', lambda *_: (Client(), {'provider_user_id': 'fixture'}))
    api = Messenger(store, service, store.owner())
    assert api.capabilities(ref)['history_mode'] == 'provider'
    assert api.history(ref, cid, limit=10, refresh=True)['fresh']
    assert api.capabilities(ref)['web_upload_mode'] == 'messenger'
