"""Mount and credential-rotation regressions using only synthetic metadata."""
import io
from types import SimpleNamespace

import pytest

from test_agentcall_archive_ingress import CALL, fixture_source
from test_agentcall_archive_push import AUTH, Boundary, boundary, frame, synthetic_mount, Bomb
from universal_userio.http_api import handler


def test_existing_unmounted_directory_is_not_an_archive_mount(boundary, tmp_path):
    _, _, source = fixture_source(tmp_path)
    boundary.mountinfo = synthetic_mount(boundary.root.parent, fstype='overlay')
    assert boundary.root.is_dir()
    assert boundary.call(frame(source))[0] == 503
    assert not list(boundary.root.iterdir()) and not boundary.attempts


def test_missing_explicit_operator_mount_setting_is_denied(boundary, tmp_path, monkeypatch):
    _, _, source = fixture_source(tmp_path)
    monkeypatch.delenv('USERIO_ARCHIVE_PUSH_MOUNT', raising=False)
    boundary.cls = handler(boundary.service, token='synthetic-service-fixture')
    assert boundary.call(frame(source))[0] == 503
    assert not list(boundary.root.iterdir()) and not boundary.attempts


@pytest.mark.parametrize('kind,opts,superopts', [('overlay','rw','rw'), ('tmpfs','rw','rw'),
                                                 ('ext4','ro','rw'), ('ext4','rw','ro')])
def test_ephemeral_or_read_only_mount_is_denied(boundary, tmp_path, kind, opts, superopts):
    _, _, source = fixture_source(tmp_path)
    boundary.mountinfo = synthetic_mount(boundary.root, fstype=kind, options=opts, superoptions=superopts)
    assert boundary.call(frame(source))[0] == 503
    assert not list(boundary.root.iterdir()) and not boundary.attempts


def test_parent_mount_requires_exact_explicit_approval_and_no_nested_overmount(boundary, tmp_path, monkeypatch):
    _, _, source = fixture_source(tmp_path)
    boundary.mountinfo = synthetic_mount(boundary.root.parent)
    assert boundary.call(frame(source))[0] == 503
    monkeypatch.setenv('USERIO_ARCHIVE_PUSH_MOUNT', str(boundary.root.parent))
    boundary.cls = handler(boundary.service, token='synthetic-service-fixture')
    boundary.mountinfo += synthetic_mount(boundary.root, mount_id=89, fstype='tmpfs')
    assert boundary.call(frame(source))[0] == 503
    boundary.mountinfo = synthetic_mount(boundary.root.parent)
    assert boundary.call(frame(source))[0] == 202


def test_mount_identity_change_during_transfer_cannot_commit(boundary, tmp_path):
    _, _, source = fixture_source(tmp_path)
    data = frame(source)
    class ChangedMount(io.BytesIO):
        def read1(self, n=-1):
            value = super().read1(n)
            if self.tell() == len(data):
                boundary.mountinfo = synthetic_mount(boundary.root, mount_id=99)
            return value
    assert boundary.call(length=len(data), stream=ChangedMount(data))[0] == 503
    assert not (boundary.root / CALL).exists() and not boundary.attempts


def test_duplicate_or_malformed_mountinfo_fails_closed(boundary, tmp_path):
    _, _, source = fixture_source(tmp_path)
    good = synthetic_mount(boundary.root)
    for bad in (good + synthetic_mount(boundary.root, mount_id=89), good + 'corrupt\n'):
        boundary.mountinfo = bad
        assert boundary.call(frame(source))[0] == 503
        assert not list(boundary.root.iterdir()) and not boundary.attempts


def test_rotated_token_colliding_with_outbound_connector_cannot_upload(boundary, tmp_path):
    credential_file = tmp_path / 'outbound-token'
    credential_file.write_text('synthetic-other-outbound')
    boundary.service.connector_registry.registrations[('fixture', 'outbound')] = (
        SimpleNamespace(_token_file=str(credential_file)),)
    credential_file.write_text(AUTH.removeprefix('Bearer '))
    assert boundary.call(length=12, stream=Bomb()) == (403, {'error': 'archive_scope_denied'})
    assert not list(boundary.root.iterdir()) and not boundary.attempts


def test_mount_device_mismatch_or_missing_kernel_metadata_refused(boundary, tmp_path, monkeypatch):
    _, _, source = fixture_source(tmp_path)
    import re
    boundary.mountinfo = re.sub(r'^(\d+ \d+) \d+:\d+', r'\1 999:999', boundary.mountinfo)
    assert boundary.call(frame(source))[0] == 503
    boundary.mountinfo_file.unlink()
    status, error = boundary.call(length=12, stream=Bomb())
    assert status == 503 and 'synthetic private mount detail' not in str(error)
    assert not list(boundary.root.iterdir()) and not boundary.attempts


def test_nested_mount_inside_archive_scope_is_denied(boundary, tmp_path):
    _, _, source = fixture_source(tmp_path)
    child = boundary.root / 'synthetic-submount'
    child.mkdir()
    boundary.mountinfo += synthetic_mount(child, mount_id=89)
    assert boundary.call(frame(source))[0] == 503
    assert list(boundary.root.iterdir()) == [child] and not boundary.attempts


def test_rotated_unreadable_outbound_credential_fails_closed(boundary, tmp_path):
    unavailable = tmp_path / 'missing-outbound-token'
    boundary.service.connector_registry.registrations[('fixture', 'outbound')] = (
        SimpleNamespace(_token_file=str(unavailable)),)
    status, error = boundary.call(length=12, stream=Bomb())
    assert status == 503 and error == {'error': 'archive_temporarily_unavailable'}
    assert not list(boundary.root.iterdir()) and not boundary.attempts


def test_ambiguous_cross_tenant_account_identity_is_denied(boundary, tmp_path):
    from test_agentcall_archive_push import ACCOUNT
    _, _, source = fixture_source(tmp_path)
    other, _ = boundary.store.create_user('synthetic-other', 'synthetic-fixture-only')
    boundary.store.register_account(account_id=ACCOUNT, provider='phone', display_name='fixture',
                                    can_read=True, can_reply=False, credential_ref='other-fixture', user_id=other.user_id)
    assert boundary.call(frame(source))[0] == 403
    assert not list(boundary.root.iterdir()) and not boundary.attempts


def test_default_off_has_no_archive_route_or_worker(tmp_path, monkeypatch):
    from http.client import HTTPConnection
    from http.server import ThreadingHTTPServer
    import threading
    from universal_userio import call_audio, agentcall_archive_push as push
    from universal_userio.service import UserIOService
    from universal_userio.store import SQLiteUserIOStore

    monkeypatch.delenv('USERIO_INBOUND_CONNECTORS', raising=False)
    monkeypatch.delenv('USERIO_ARCHIVE_PUSH_MOUNT', raising=False)
    absent = tmp_path / 'never-created-archive'
    monkeypatch.setattr(call_audio, 'ARCHIVE', absent)
    def forbidden(*args, **kwargs):
        pytest.fail('disabled archive path started a worker or passive ingress')
    monkeypatch.setattr(push.NativeArchive, '__init__', forbidden)
    monkeypatch.setattr(push.ArchivePushReceiver, '__init__', forbidden)
    monkeypatch.setattr(push, 'prepare_frame', forbidden)
    store = SQLiteUserIOStore(tmp_path / 'default-off.sqlite')
    service = UserIOService(store, None, None)
    monkeypatch.setattr(service, 'receive', forbidden)
    try:
        cls = handler(service, token='synthetic-service-fixture')
        dispatch = SimpleNamespace(cls=cls)
        for credential in ('', AUTH, 'Bearer synthetic-service-fixture'):
            assert Boundary.call(dispatch, credential=credential, length=100, stream=Bomb()) == (404, {'error': 'not found'})
        # Send headers only on a real loopback connection. A read of the
        # advertised body would block; the disabled route responds immediately.
        with ThreadingHTTPServer(('127.0.0.1', 0), cls) as server:
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            connection = HTTPConnection('127.0.0.1', server.server_port, timeout=2)
            try:
                connection.putrequest('POST', '/v1/internal/phone-archives')
                connection.putheader('Authorization', 'Bearer synthetic-service-fixture')
                connection.putheader('Content-Type', 'application/vnd.userio.phone-archive.v1')
                connection.putheader('Content-Length', '100')
                connection.endheaders()
                response = connection.getresponse()
                assert response.status == 404
                assert response.read()
            finally:
                connection.close()
                server.shutdown()
                thread.join(timeout=5)
        assert not absent.exists()
        assert store._connection.execute('SELECT COUNT(*) FROM messages').fetchone()[0] == 0
        assert store._connection.execute("SELECT COUNT(*) FROM settings WHERE key LIKE 'agentcall_archive_owner_v1:%'").fetchone()[0] == 0
    finally:
        store.close()


def test_legacy_telegram_ingress_still_works_without_archive_registration(tmp_path, monkeypatch):
    import json
    from universal_userio import call_audio, agentcall_archive_push as push
    from universal_userio.service import UserIOService
    from universal_userio.store import SQLiteUserIOStore
    monkeypatch.delenv('USERIO_ARCHIVE_PUSH_MOUNT', raising=False)
    absent = tmp_path / 'never-created-archive'
    monkeypatch.setattr(call_audio, 'ARCHIVE', absent)
    def forbidden(*args, **kwargs):
        pytest.fail('legacy Telegram ingress started an archive worker')
    monkeypatch.setattr(push.NativeArchive, '__init__', forbidden)
    store = SQLiteUserIOStore(tmp_path / 'legacy-ingress.sqlite')
    user, account = store.owner().user_id, 'telegram:123'
    store.register_account(account_id=account, provider='telegram', display_name='fixture',
                           can_read=True, can_reply=False, credential_ref='fixture')
    secret = tmp_path / 'synthetic-legacy-token'
    secret.write_text('synthetic-legacy-token')
    secret.chmod(0o600)
    monkeypatch.setenv('USERIO_INBOUND_CONNECTORS', json.dumps([
        {'user_id': user, 'account_ref': account, 'token_file': str(secret)}]))
    try:
        cls = handler(UserIOService(store, None, None), token='synthetic-service-fixture')
        dispatch = SimpleNamespace(cls=cls)
        credential = 'Bearer synthetic-legacy-token'
        assert Boundary.call(dispatch, credential=credential, length=100, stream=Bomb())[0] == 404
        message = {'schema': 'universal.inbox.message.v1', 'source': 'telegram',
                   'message_id': account + '|42:1', 'sender': 'fixture', 'peer_id': '42',
                   'body': 'synthetic incoming', 'direction': 'incoming', 'received_at': 1}
        payload = json.dumps({'route_id': 'telegram', 'account_id': account, 'message': message}).encode()
        assert Boundary.call(dispatch, payload, credential=credential,
                             path='/v1/messages', content='application/json')[0] == 202
        assert store.message(message['message_id'], source='telegram', user_id=user)['body'] == 'synthetic incoming'
        assert not absent.exists()
        assert store._connection.execute("SELECT COUNT(*) FROM settings WHERE key LIKE 'agentcall_archive_owner_v1:%'").fetchone()[0] == 0
    finally:
        store.close()
