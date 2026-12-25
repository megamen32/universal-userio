"""Archive push receipts must authorize the actual HTTP audio/transcript reader."""
from contextlib import contextmanager
from http.client import HTTPConnection
from http.server import ThreadingHTTPServer
import json
import threading

from test_agentcall_archive_ingress import CALL, PEER, fixture_source
from test_agentcall_archive_push import ACCOUNT, boundary, frame
from universal_userio.contracts import InboxMessage

MID = 'agentcall-archive-' + CALL
OWNER = 'synthetic-service-fixture'


@contextmanager
def reader(boundary):
    with ThreadingHTTPServer(('127.0.0.1', 0), boundary.cls) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()

        def get(path, token=OWNER):
            connection = HTTPConnection('127.0.0.1', server.server_port, timeout=5)
            try:
                connection.request('GET', path, headers={'Authorization': 'Bearer ' + token,
                                                         'Range': 'bytes=44-47'})
                response = connection.getresponse()
                return response.status, response.read()
            finally:
                connection.close()
        try:
            yield get
        finally:
            server.shutdown()
            thread.join(timeout=5)


def audio_path(cid):
    return '/v1/conversations/' + cid + '/call-audio/' + MID + '/caller'


def test_reassigned_account_does_not_expose_new_archive_to_previous_tenant(boundary, tmp_path):
    _, _, source = fixture_source(tmp_path)
    legacy, legacy_token = boundary.store.create_user('synthetic-previous', 'synthetic-fixture-only')
    boundary.store.register_account(account_id=ACCOUNT, provider='phone', display_name='old fixture',
        can_read=True, can_reply=False, credential_ref='old-fixture', enabled=False, user_id=legacy.user_id)
    boundary.store.bind_channel_route(user_id=legacy.user_id, source='phone', route_id='phone')
    for capability in ('read', 'download'):
        boundary.store.set_user_capability(capability, True, user_id=legacy.user_id)
    old_cid, _ = boundary.original(InboxMessage(source='phone', message_id=MID, sender=CALL,
        body='Звонок завершён', direction='system', received_at=1, peer_id=PEER),
        route_id='phone', account_ref=ACCOUNT, user_id=legacy.user_id, passive=True)
    # Even a native-looking old row that reuses this UUID must not bypass
    # the v1 claim if the removable receipt disappears.
    old_alias = 'synthetic-native-call-end'
    boundary.original(InboxMessage(source='phone', message_id=old_alias, sender=CALL,
        body='Звонок завершён', direction='system', received_at=2, peer_id=PEER),
        route_id='phone', account_ref=ACCOUNT, user_id=legacy.user_id, passive=True)
    old_alias_path = '/v1/conversations/' + old_cid + '/call-audio/' + old_alias + '/caller'
    assert boundary.call(frame(source))[0] == 202
    new_cid = boundary.stored()['conversation_id']
    with reader(boundary) as get:
        # The active account has the same legacy provider ID + peer + call UUID.
        # Its v1 owner receipt, not those reusable identifiers, is authoritative.
        status, data = get('/v1/conversations/' + old_cid, legacy_token)
        assert status == 200
        assert 'call_audio' not in json.loads(data)['messages'][0]
        assert get(audio_path(old_cid), legacy_token)[0] == 404
        status, data = get('/v1/conversations/' + new_cid)
        assert status == 200 and json.loads(data)['messages'][0]['call_audio']['complete']
        assert get(audio_path(new_cid))[0] == 206
        # The file-side receipt is not the only durable ownership fact.
        # Missing/replaced v1 receipts must never fall back to native/legacy
        # access, even for the original owner, until the exact proof returns.
        receipt_path = boundary.root / CALL / 'reserve-source.json'
        verified = receipt_path.read_bytes()
        receipt_path.unlink()
        assert 'call_audio' not in json.loads(get('/v1/conversations/' + old_cid, legacy_token)[1])['messages'][0]
        assert get(audio_path(old_cid), legacy_token)[0] == 404
        assert get(old_alias_path, legacy_token)[0] == 404
        assert 'call_audio' not in json.loads(get('/v1/conversations/' + new_cid)[1])['messages'][0]
        assert get(audio_path(new_cid))[0] == 404
        receipt_path.write_text(json.dumps({'host': 'server-44', 'fingerprint': json.loads(verified)['fingerprint']}))
        assert get(audio_path(old_cid), legacy_token)[0] == 404
        assert get(old_alias_path, legacy_token)[0] == 404
        assert get(audio_path(new_cid))[0] == 404
        receipt_path.write_bytes(verified)
        assert get(audio_path(new_cid))[0] == 206
        assert get(audio_path(old_cid), legacy_token)[0] == 404


def test_pending_push_receipt_cannot_expose_recording_until_reconciled(boundary, tmp_path, monkeypatch):
    from universal_userio.agentcall_archive_bridge import NativeArchive
    _, _, source = fixture_source(tmp_path)
    real = NativeArchive.command

    def interrupt(proc, command, status):
        if command == 'publish':
            raise OSError('synthetic receipt failure')
        return real(proc, command, status)

    monkeypatch.setattr(NativeArchive, 'command', interrupt)
    data = frame(source)
    assert boundary.call(data)[0] == 503
    cid = boundary.stored()['conversation_id']
    with reader(boundary) as get:
        assert 'call_audio' not in json.loads(get('/v1/conversations/' + cid)[1])['messages'][0]
        assert get(audio_path(cid))[0] == 404
        monkeypatch.setattr(NativeArchive, 'command', real)
        assert boundary.call(data)[0] == 202
        assert get(audio_path(cid))[0] == 206
        assert len(boundary.attempts) == 1


def test_legacy_exact_ssh_receipt_remains_compatible_without_v1_claim(boundary, tmp_path):
    from universal_userio import call_audio
    from universal_userio.agentcall_archive_ownership import lookup
    _, _, source = fixture_source(tmp_path)
    receipt = source / 'reserve-source.json'
    receipt.write_text(json.dumps({'host': 'server-44', 'fingerprint': 'a' * 64}))
    conv = {'source': 'phone', 'id': 'fixture', 'account_ref': ACCOUNT, 'peer_id': PEER}
    message = {'source': 'phone', 'conversation_id': 'fixture', 'sender': CALL,
               'message_id': MID, 'direction': 'system', 'body': 'Звонок завершён'}
    assert lookup(boundary.store, CALL) is None
    assert call_audio.recording(conv, message, source.parent, user_id=boundary.user,
                                store=boundary.store)['complete']
    # The legacy importer always writes its exact source receipt. A reserve
    # message with no receipt is ambiguous, not a native recording.
    receipt.unlink()
    assert call_audio.recording(conv, message, source.parent, user_id=boundary.user,
                                store=boundary.store) is None
    # Truly native messages retain their established no-receipt behavior.
    assert call_audio.recording(conv, {**message, 'message_id': 'synthetic-native-end'},
                                source.parent, user_id=boundary.user, store=boundary.store)['complete']
