"""Synthetic completed archive through real HTTP dispatch, without a socket."""
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import sqlite3
import struct
from email.message import Message
from types import SimpleNamespace

import pytest

from test_agentcall_archive_ingress import CALL, PEER, fixture_source
from universal_userio.agentcall_archive_ingress import FILES, MAX_CALL_BYTES
from universal_userio import call_audio
from universal_userio.http_api import handler
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

PATH = '/v1/internal/phone-archives'
CONTENT = 'application/vnd.userio.phone-archive.v1'
ACCOUNT = 'phone100'
AUTH = 'Bearer synthetic-archive-fixture'


def canonical(value):
    return json.dumps(value, sort_keys=True, separators=(',', ':')).encode()


def frame(folder, *, changes=None, transform=None):
    parts = {name: (folder / name).read_bytes() for name in FILES}
    if transform:
        transform(parts)
    value = {'version': 1, 'source_node': 'server-44', 'call_id': CALL,
             'account_ref': ACCOUNT, 'peer_ref': PEER, 'files': {
                 name: {'bytes': len(data), 'sha256': hashlib.sha256(data).hexdigest()}
                 for name, data in parts.items()}}
    value.update(changes or {})
    value['fingerprint'] = hashlib.sha256(canonical(value)).hexdigest()
    raw = canonical(value)
    return struct.pack('!I', len(raw)) + raw + b''.join(parts[name] for name in sorted(FILES))


class Bomb(io.BytesIO):
    def read(self, *args):
        pytest.fail('unauthorized or oversized request body was read')
    read1 = read


def synthetic_mount(path, *, mount_id=88, fstype='ext4', options='rw', superoptions='rw'):
    """Fake mount metadata only: no test mounts or kernel mount changes."""
    dev = path.stat().st_dev
    escaped = str(path).replace('\\', r'\134').replace(' ', r'\040').replace('\t', r'\011').replace('\n', r'\012')
    return f'{mount_id} 1 {os.major(dev)}:{os.minor(dev)} / {escaped} {options} - {fstype} /dev/fixture {superoptions}\n'


class Boundary:
    def __init__(self, tmp_path, monkeypatch, *, scope=True):
        self.root = tmp_path / 'archive'
        self.root.mkdir(mode=0o700)
        self.store = SQLiteUserIOStore(tmp_path / 'fixture.sqlite')
        self.user = self.store.owner().user_id
        self.store.register_account(account_id=ACCOUNT, provider='phone', display_name='fixture',
                                    can_read=True, can_reply=False, credential_ref='fixture')
        self.service = UserIOService(self.store, None, None)
        self.attempts = []
        self.original = self.service.receive
        self.secret = tmp_path / 'scope-token'
        self.secret.write_text(AUTH.removeprefix('Bearer '))
        self.secret.chmod(0o600)
        self.entry = {'user_id': self.user, 'account_ref': ACCOUNT, 'token_file': str(self.secret)}
        if scope:
            self.entry.update(scope='phone-archive-v1', source_node='server-44', peer_refs=[PEER])
        monkeypatch.setenv('USERIO_INBOUND_CONNECTORS', json.dumps([self.entry]))
        monkeypatch.setattr(call_audio, 'ARCHIVE', self.root)
        from universal_userio import agentcall_archive_push as push
        self.mountinfo_file = tmp_path / "mountinfo-fixture"
        self.mountinfo = synthetic_mount(self.root)
        monkeypatch.setenv('USERIO_ARCHIVE_PUSH_MOUNT', str(self.root))
        from universal_userio import agentcall_archive_bridge as bridge
        monkeypatch.setattr(bridge, 'ARCHIVE_HELPER', os.environ['USERIO_TEST_ARCHIVE_HELPER'])
        original_config = push.ArchivePushReceiver._config
        monkeypatch.setattr(push.ArchivePushReceiver, '_config', lambda receiver, entry, length:
            dict(original_config(receiver, entry, length), fixture_mountinfo=str(self.mountinfo_file),
                 fixture_free_bytes=shutil.disk_usage(self.root).free))
        monkeypatch.setattr(shutil, 'disk_usage', lambda _: SimpleNamespace(free=99 * 1024**3))
        self.service.receive = self._receive
        self.cls = handler(self.service, token='synthetic-service-fixture')

    @property
    def mountinfo(self):
        return self.mountinfo_file.read_text()

    @mountinfo.setter
    def mountinfo(self, value):
        self.mountinfo_file.write_text(value)

    def _receive(self, message, **kwargs):
        self.attempts.append((message, kwargs))
        return self.original(message, **kwargs)

    def call(self, body=b'', *, credential=AUTH, path=PATH, length=None, stream=None,
             additional=None, content=CONTENT):
        h = object.__new__(self.cls)
        h.path = path
        h.headers = Message()
        h.headers['Authorization'] = credential
        h.headers['Content-Type'] = content
        h.headers['Content-Length'] = str(len(body) if length is None else length)
        for key, value in additional or []:
            h.headers[key] = value
        h.rfile = stream if stream is not None else io.BytesIO(body)
        h.connection = SimpleNamespace(settimeout=lambda _: None)
        h.close_connection = False
        result = []
        h._reply = lambda status, payload, headers=None: result.append((status, payload))
        h.do_POST()
        assert len(result) == 1
        return result[0]

    def stored(self):
        return self.store.message('agentcall-archive-' + CALL, source='phone', user_id=self.user)


@pytest.fixture
def boundary(tmp_path, monkeypatch):
    b = Boundary(tmp_path, monkeypatch)
    try:
        yield b
    finally:
        b.store.close()


def test_http_receiver_publishes_exact_completed_archive_only_once(boundary, tmp_path):
    _, _, source = fixture_source(tmp_path)
    body = frame(source)
    status, result = boundary.call(body)
    assert status == 202 and result == {'ok': True, 'duplicate': False}
    folder = boundary.root / CALL
    before = {p.name: (p.stat().st_ino, p.read_bytes()) for p in folder.iterdir()}
    assert set(before) == FILES | {'reserve-source.json'}
    receipt = json.loads(before['reserve-source.json'][1])
    assert receipt['published'] is True
    assert boundary.stored()['sender'] == CALL
    assert len(boundary.attempts) == 1 and boundary.attempts[0][1]['passive'] is True
    assert boundary.call(body) == (200, {'ok': True, 'duplicate': True})
    assert len(boundary.attempts) == 1
    assert before == {p.name: (p.stat().st_ino, p.read_bytes()) for p in folder.iterdir()}


@pytest.mark.parametrize('field,value', [('account_ref', 'other'), ('peer_ref', 'phone:v1:' + 'b'*64),
                                        ('source_node', 'server-100')])
def test_exact_binding_is_required(boundary, tmp_path, field, value):
    _, _, source = fixture_source(tmp_path)
    assert boundary.call(frame(source, changes={field: value}))[0] == 403
    assert not list(boundary.root.iterdir()) and not boundary.attempts


@pytest.mark.parametrize('credential', ['', 'Bearer synthetic-service-fixture', 'Bearer foreign'])
def test_general_or_unverified_bearer_cannot_read_body(boundary, credential):
    assert boundary.call(credential=credential, length=100, stream=Bomb())[0] == 403
    assert not boundary.attempts and not list(boundary.root.iterdir())
    from universal_userio.agentcall_archive_ownership import lookup
    assert lookup(boundary.store, CALL) is None


def test_legacy_message_ingress_token_is_not_archive_authority(tmp_path, monkeypatch):
    b = Boundary(tmp_path, monkeypatch, scope=False)
    try:
        assert b.call(length=100, stream=Bomb())[0] == 404
        assert not list(b.root.iterdir())
    finally:
        b.store.close()


def test_scoped_token_cannot_use_generic_message_ingress(boundary):
    assert boundary.call(path='/v1/messages', content='application/json', length=10, stream=Bomb())[0] == 403
    assert not boundary.attempts


@pytest.mark.parametrize('additional,length', [([], MAX_CALL_BYTES + 70000),
                                                ([('Transfer-Encoding', 'chunked')], 12),
                                                ([('Content-Length', '12')], 12)])
def test_invalid_or_ambiguous_wire_size_refuses_before_body(boundary, additional, length):
    assert boundary.call(length=length, additional=additional, stream=Bomb())[0] in {400, 413}
    assert not list(boundary.root.iterdir())


def test_hash_mismatch_and_partial_frame_never_visible(boundary, tmp_path):
    _, _, source = fixture_source(tmp_path)
    data = frame(source)
    bad = data[:-1] + bytes([data[-1] ^ 1])
    for body in (bad, data[:-1]):
        assert boundary.call(body)[0] == 400
        assert not (boundary.root / CALL).exists() and not boundary.attempts
        assert not list(boundary.root.iterdir())
    from universal_userio.agentcall_archive_ownership import lookup
    assert lookup(boundary.store, CALL) is None


def test_manifest_job_and_transcript_identity_are_checked_even_with_valid_hash(boundary, tmp_path):
    _, _, source = fixture_source(tmp_path)
    for name, transform in [('manifest.json', lambda x: x['peerFields'].update(peerRef='phone:v1:'+'b'*64)),
                            ('transcription-job.json', lambda x: x.update(status='PENDING')),
                            ('transcript.json', lambda x: x.update(callId='different'))]:
        def corrupt(parts):
            value = json.loads(parts[name]); transform(value); parts[name] = canonical(value)
        assert boundary.call(frame(source, transform=corrupt))[0] == 400
        assert not (boundary.root / CALL).exists() and not boundary.attempts


def test_existing_foreign_empty_directory_is_not_overwritten(boundary, tmp_path):
    _, _, source = fixture_source(tmp_path)
    destination = boundary.root / CALL
    destination.mkdir()
    ino = destination.stat().st_ino
    assert boundary.call(frame(source))[0] == 409
    assert destination.stat().st_ino == ino and not list(destination.iterdir())
    assert not boundary.attempts


def test_retry_after_failed_publish_uses_committed_archive(boundary, tmp_path):
    _, _, source = fixture_source(tmp_path)
    body = frame(source)
    def fail(*args, **kwargs):
        raise OSError('synthetic-private-detail')
    boundary.service.receive = fail
    code, error = boundary.call(body)
    assert code == 503 and 'synthetic-private-detail' not in str(error)
    folder = boundary.root / CALL
    ino = (folder / 'caller.wav').stat().st_ino
    assert not json.loads((folder / 'reserve-source.json').read_text())['published']
    boundary.service.receive = boundary._receive
    assert boundary.call(body)[0] == 202
    assert (folder / 'caller.wav').stat().st_ino == ino
    assert len(boundary.attempts) == 1 and boundary.stored() is not None


def test_missing_archive_mount_does_not_create_a_fallback_directory(boundary, tmp_path):
    _, _, source = fixture_source(tmp_path)
    boundary.root.rmdir()
    assert boundary.call(frame(source))[0] == 503
    assert not boundary.root.exists() and not boundary.attempts


def test_same_fingerprint_retry_with_different_bytes_is_rejected(boundary, tmp_path):
    _, _, source = fixture_source(tmp_path)
    body = frame(source)
    assert boundary.call(body)[0] == 202
    folder = boundary.root / CALL
    inode = (folder / 'caller.wav').stat().st_ino
    assert boundary.call(body[:-1] + bytes([body[-1] ^ 1]))[0] == 400
    assert (folder / 'caller.wav').stat().st_ino == inode and len(boundary.attempts) == 1


def test_changed_valid_fingerprint_preserves_imported_content(boundary, tmp_path):
    _, _, source = fixture_source(tmp_path)
    assert boundary.call(frame(source))[0] == 202
    def modify(parts):
        parts['timeline.md'] += b'\nsynthetic update'
    assert boundary.call(frame(source, transform=modify))[0] == 409
    assert (boundary.root / CALL / 'timeline.md').read_bytes() == (source / 'timeline.md').read_bytes()
    assert len(boundary.attempts) == 1


def test_producer_frame_matches_wire_and_rejects_wrong_binding(boundary, tmp_path):
    from universal_userio.agentcall_archive_push import prepare_frame
    _, _, source = fixture_source(tmp_path)
    descriptor, length, it = prepare_frame(CALL, ACCOUNT, PEER, root=source.parent)
    data = b''.join(it)
    assert len(data) == length and data == frame(source)
    assert descriptor['source_node'] == 'server-44'
    assert boundary.call(data)[0] == 202
    with pytest.raises(ValueError):
        prepare_frame(CALL, ACCOUNT, 'phone:v1:' + 'b'*64, root=source.parent)


def test_receipt_failure_after_inbox_commit_does_not_publish_twice(boundary, tmp_path, monkeypatch):
    from universal_userio.agentcall_archive_bridge import NativeArchive
    _, _, source = fixture_source(tmp_path)
    real = NativeArchive.command
    def fail_once(proc, command, status):
        if command == 'publish':
            raise OSError('synthetic-private-detail')
        return real(proc, command, status)
    monkeypatch.setattr(NativeArchive, 'command', fail_once)
    body = frame(source)
    assert boundary.call(body)[0] == 503
    assert boundary.stored() is not None and len(boundary.attempts) == 1
    monkeypatch.setattr(NativeArchive, 'command', real)
    assert boundary.call(body)[0] == 202
    assert boundary.call(body)[0] == 200
    assert len(boundary.attempts) == 1


def test_disabled_account_and_colliding_rotated_service_token_fail_closed(boundary, tmp_path):
    _, _, source = fixture_source(tmp_path)
    boundary.store.register_account(account_id=ACCOUNT, provider='phone', display_name='fixture',
                                    can_read=True, can_reply=False, credential_ref='fixture', enabled=False)
    assert boundary.call(frame(source))[0] == 403
    boundary.secret.write_text('synthetic-service-fixture')
    assert boundary.call(credential='Bearer synthetic-service-fixture', length=12, stream=Bomb())[0] == 403
    assert not list(boundary.root.iterdir()) and not boundary.attempts


def test_symlink_receipt_and_archive_directory_are_never_followed(boundary, tmp_path):
    _, _, source = fixture_source(tmp_path)
    folder = boundary.root / CALL
    folder.symlink_to(source, target_is_directory=True)
    assert boundary.call(frame(source))[0] == 409
    assert folder.is_symlink() and not (source / 'reserve-source.json').exists()
    folder.unlink(); folder.mkdir()
    (folder / 'reserve-source.json').symlink_to(source / 'manifest.json')
    assert boundary.call(frame(source))[0] == 409
    assert (folder / 'reserve-source.json').is_symlink()
    assert not boundary.attempts


def test_pure_scope_and_descriptor_denials(tmp_path, boundary):
    from universal_userio.agentcall_archive_wire import valid_registration
    _, _, source = fixture_source(tmp_path)
    raw = frame(source)
    n, = struct.unpack('!I', raw[:4])
    descriptor = json.loads(raw[4:4+n])
    bare = {k: v for k,v in descriptor.items() if k != 'fingerprint'}
    for files in ({**bare['files'], '../outside': {'bytes': 1, 'sha256': 'a'*64}},
                  {**bare['files'], 'caller.wav': {'bytes': True, 'sha256': 'a'*64}},
                  {**bare['files'], 'assistant.wav': {'bytes': 300*1024**2, 'sha256': 'a'*64}}):
        invalid = {**bare, 'files': files}
        invalid['fingerprint'] = hashlib.sha256(canonical(invalid)).hexdigest()
        header = canonical(invalid)
        assert boundary.call(struct.pack('!I', len(header)) + header + raw[4+n:])[0] == 400
    duplicate_header = raw[4:4+n-1] + b',"version":1}'
    assert boundary.call(struct.pack('!I', len(duplicate_header)) + duplicate_header + raw[4+n:])[0] == 400
    entry = {'scope': 'phone-archive-v1', 'source_node': 'server-44', 'account_ref': ACCOUNT,
             'user_id': 'fixture', 'token_file': '/synthetic/fixture', 'peer_refs': [PEER]}
    assert valid_registration(entry)
    for bad in ({**entry, 'peer_refs': []}, {**entry, 'peer_refs': ['*']},
                {**entry, 'source_node': 'server-100'}, {**entry, 'scope': 'full_access'}):
        assert not valid_registration(bad)


def test_deleted_inbox_receipt_does_not_reappear(boundary, tmp_path):
    _, _, source = fixture_source(tmp_path)
    body = frame(source)
    assert boundary.call(body)[0] == 202
    with boundary.store._connection:
        boundary.store._connection.execute('UPDATE messages SET deleted_at=1 WHERE user_id=? AND message_id=?',
                                            (boundary.user, 'agentcall-archive-' + CALL))
    assert boundary.stored() is None
    assert boundary.call(body)[0] == 409
    assert boundary.stored() is None and len(boundary.attempts) == 1


def test_space_reserve_denial_does_not_stage_or_publish(boundary, tmp_path, monkeypatch):
    _, _, source = fixture_source(tmp_path)
    monkeypatch.setattr(shutil, 'disk_usage', lambda _: SimpleNamespace(free=1024))
    assert boundary.call(frame(source))[0] == 503
    assert not list(boundary.root.iterdir()) and not boundary.attempts


def test_archive_token_has_no_generic_get_authority(boundary):
    h = object.__new__(boundary.cls)
    h.headers = Message()
    h.headers['Authorization'] = AUTH
    h.path = '/v1/conversations'
    results = []
    h._reply = lambda status, payload, headers=None: results.append((status, payload))
    h.do_GET()
    assert results == [(403, {'error': 'inbound_scope_denied'})]


def test_malformed_non_ascii_bearer_is_static_denial(boundary):
    assert boundary.call(credential='Bearer malformed-é', length=12, stream=Bomb()) == (403, {'error': 'archive_scope_denied'})


def test_real_loopback_http_transport_preserves_binary_frame(boundary, tmp_path):
    from http.client import HTTPConnection
    from http.server import ThreadingHTTPServer
    import threading
    _, _, source = fixture_source(tmp_path)
    payload = frame(source)
    with ThreadingHTTPServer(('127.0.0.1', 0), boundary.cls) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        connection = HTTPConnection('127.0.0.1', server.server_port, timeout=5)
        try:
            connection.request('POST', PATH, body=payload,
                               headers={'Authorization': AUTH, 'Content-Type': CONTENT})
            response = connection.getresponse()
            assert response.status == 202
            assert json.loads(response.read()) == {'ok': True, 'duplicate': False}
        finally:
            connection.close()
            server.shutdown(); thread.join(timeout=5)
    assert len(boundary.attempts) == 1


def test_failed_commit_keeps_immutable_claim_until_exact_retry(boundary, tmp_path, monkeypatch):
    from universal_userio.agentcall_archive_bridge import NativeArchive
    from universal_userio.agentcall_archive_ownership import lookup, claim, ArchiveConflict
    _, _, source = fixture_source(tmp_path)
    body = frame(source)
    real = NativeArchive.command

    def unknown(proc, instruction, status):
        if instruction == 'commit':
            raise OSError('synthetic unknown commit')
        return real(proc, instruction, status)

    monkeypatch.setattr(NativeArchive, 'command', unknown)
    assert boundary.call(body)[0] == 503
    saved = lookup(boundary.store, CALL)
    assert saved['user_id'] == boundary.user and saved['account_ref'] == ACCOUNT
    assert boundary.store._connection.execute('PRAGMA synchronous').fetchone()[0] == 1
    assert not list(boundary.root.iterdir()) and not boundary.attempts
    monkeypatch.setattr(NativeArchive, 'command', real)
    # An independently valid changed file fingerprint may not overwrite the
    # durable claim, even when the first native commit was not observed.
    changed = frame(source, transform=lambda parts: parts.__setitem__(
        'transcript.txt', parts['transcript.txt'] + b'\nsynthetic change'))
    assert boundary.call(changed)[0] == 409
    assert lookup(boundary.store, CALL) == saved
    assert not list(boundary.root.iterdir()) and not boundary.attempts
    with pytest.raises(ArchiveConflict):
        claim(boundary.store, {**boundary.entry, 'user_id': 'synthetic-other-tenant'}, saved)
    assert lookup(boundary.store, CALL) == saved
    # Reopen DB to prove the claim exists independently of the connection.
    with sqlite3.connect(boundary.store._path) as db:
        row = db.execute('SELECT value FROM settings WHERE key=?', ('agentcall_archive_owner_v1:' + CALL,)).fetchone()
        assert json.loads(row[0]) == saved
    assert boundary.call(body)[0] == 202
    assert boundary.call(body)[0] == 200
    assert lookup(boundary.store, CALL) == saved and len(boundary.attempts) == 1
