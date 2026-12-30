"""Fast unit<2s/max20s: archive durability and inbox dedup after interruption."""
import hashlib
import io
import json
import os
import shutil
import tarfile
import wave

import pytest

from universal_userio.agentcall_archive_ingress import ArchiveIngress, FILES, LocalArchives, receive_tar
from universal_userio.call_audio import recording

CALL = '22222222-3333-4444-8555-666666666666'
PEER = 'phone:v1:' + 'a'*64


def fixture_source(tmp_path):
    folder = tmp_path/'remote'/CALL; folder.mkdir(parents=True)
    manifest = {'callId':CALL,'complete':True,'sampleRate':8000,
                'finishedAt':'2026-10-14T00:00:00+00:00',
                'peerFields':{'accountRef':'phone100','peerRef':PEER,'peerLabel':'Тест'}}
    transcript = {'callId':CALL,'tracks':{
        'caller':{'segments':[{'text':'Здравствуйте'}]},
        'assistant':{'segments':[{'text':'Я вас слышу'}]}}}
    for name, data in [('manifest.json',manifest),('transcript.json',transcript),
                       ('transcription-job.json',{'callId':CALL,'status':'COMPLETE'})]:
        (folder/name).write_text(json.dumps(data))
    for name in ('transcript.txt','timeline.md'): (folder/name).write_text('Текст')
    for name in ('caller.wav','assistant.wav'):
        with wave.open(str(folder/name),'wb') as audio:
            audio.setparams((1,2,8000,0,'NONE','not compressed')); audio.writeframes(b'\x01\x00'*800)
    item = {'call_id':CALL,'manifest':manifest,'fingerprint':'f'*64,
            'bytes':sum((folder/n).stat().st_size for n in FILES),
            'manifest_sha256':hashlib.sha256((folder/'manifest.json').read_bytes()).hexdigest(),
            'transcript_sha256':hashlib.sha256((folder/'transcript.json').read_bytes()).hexdigest()}
    class Source:
        copies = 0
        def list(self): return [item]
        def copy(self, item, destination):
            self.copies += 1
            for n in FILES: shutil.copyfile(folder/n,destination/n)
    return Source(), item, folder


def test_interrupted_publish_resumes_existing_archive_once_without_duplicate(tmp_path):
    source, _, _ = fixture_source(tmp_path)
    class Publisher:
        attempts = []; delivered = []
        def publish(self, message):
            self.attempts.append(message.copy())
            if len(self.attempts) == 1: raise ConnectionError('inbox temporarily unavailable')
            self.delivered.append(message.copy())
    publisher = Publisher()
    ingress = ArchiveIngress(source,publisher,archive=tmp_path/'archive',state=tmp_path/'state.json')
    assert ingress.sync_once() == 0
    assert (tmp_path/'archive'/CALL/'caller.wav').is_file()
    assert json.loads((tmp_path/'state.json').read_text())['calls'][CALL]['published'] is False
    assert ingress.sync_once() == 1
    assert ingress.sync_once() == 0
    assert source.copies == 1 and len(publisher.delivered) == 1
    assert publisher.attempts[0]['message_id'] == publisher.attempts[1]['message_id']
    conv = {'id':'accepted','source':'phone','account_ref':'phone100','peer_id':PEER}
    audio = recording(conv,dict(publisher.delivered[0],conversation_id='accepted'),root=tmp_path/'archive')
    assert audio['complete'] and [x['transcript'] for x in audio['tracks']] == ['Здравствуйте','Я вас слышу']


def test_invalid_pcm_is_never_committed_or_published(tmp_path):
    source, _, folder = fixture_source(tmp_path)
    (folder/'caller.wav').write_bytes(b'broken')
    class Publisher:
        def publish(self, message): pytest.fail('invalid audio must not reach inbox')
    ingress = ArchiveIngress(source,Publisher(),archive=tmp_path/'archive',state=tmp_path/'state.json')
    assert ingress.sync_once() == 0
    assert ingress.sync_once() == 0
    assert source.copies == 1
    assert not (tmp_path/'archive'/CALL).exists()
    assert list((tmp_path/'archive').iterdir()) == []


def test_existing_foreign_archive_is_preserved(tmp_path):
    source, _, _ = fixture_source(tmp_path)
    folder = tmp_path/'archive'/CALL; folder.mkdir(parents=True)
    (folder/'caller.wav').write_bytes(b'owned by another producer')
    class Publisher:
        def publish(self, message): pytest.fail('collision must not reach inbox')
    ingress = ArchiveIngress(source,Publisher(),archive=tmp_path/'archive',state=tmp_path/'state.json')
    assert ingress.sync_once() == 0
    assert (folder/'caller.wav').read_bytes() == b'owned by another producer'
    assert source.copies == 0


def test_partial_tar_does_not_pass_archive_completeness(tmp_path):
    stream = io.BytesIO()
    with tarfile.open(fileobj=stream,mode='w') as tar:
        info = tarfile.TarInfo('manifest.json'); info.size = 2
        tar.addfile(info,io.BytesIO(b'{}'))
    stream.seek(0)
    with pytest.raises(ValueError,match='incomplete'): receive_tar(stream,tmp_path)


def test_reserve_sync_deferral_uses_closed_static_reason_codes():
    from universal_userio.agentcall_archive_ingress import deferred_reason

    assert deferred_reason(TimeoutError('private detail')) == 'transfer_timeout'
    assert deferred_reason(ConnectionError('private detail')) == 'connection_failed'
    assert deferred_reason(OSError('private detail')) == 'io_failed'
    assert deferred_reason(ValueError('private detail')) == 'validation_rejected'
    assert deferred_reason(type('private-class-name', (ValueError,), {})('secret')) == 'validation_rejected'

def _copy_fixture_to_local(tmp_path, *, complete=True, recording_host=None):
    source, item, folder = fixture_source(tmp_path)
    local = tmp_path / 'local'
    local.mkdir()
    target = local / CALL
    shutil.copytree(folder, target)
    if not complete:
        (target / 'transcription-job.json').write_text(json.dumps({'callId': CALL, 'status': 'PROCESSING'}))
    if recording_host:
        manifest = json.loads((target / 'manifest.json').read_text())
        manifest['recordingHost'] = recording_host
        (target / 'manifest.json').write_text(json.dumps(manifest))
    return local


def test_local_archive_source_imports_completed_call_once(tmp_path):
    local = _copy_fixture_to_local(tmp_path)
    publisher = type('Publisher', (), {'messages': [], 'publish': lambda self, message: self.messages.append(message)})()
    ingress = ArchiveIngress(LocalArchives(local), publisher, archive=tmp_path/'archive', state=tmp_path/'state.json', min_free_bytes=0)
    assert ingress.sync_once() == 1
    assert ingress.sync_once() == 0
    assert len(publisher.messages) == 1
    assert (local / CALL / 'manifest.json').is_file()


def test_missing_recording_host_uses_configured_server88(tmp_path, monkeypatch):
    local = _copy_fixture_to_local(tmp_path)
    monkeypatch.setenv('USERIO_ARCHIVE_RECORDING_HOST', 'server-88')
    publisher = type('Publisher', (), {'messages': [], 'publish': lambda self, message: self.messages.append(message)})()
    ingress = ArchiveIngress(LocalArchives(local), publisher, archive=tmp_path/'archive', state=tmp_path/'state.json',
                             recording_host='server-88', min_free_bytes=0)
    assert ingress.sync_once() == 1


def test_wrong_recording_host_skips_call_and_continues(tmp_path, monkeypatch):
    source, item, _ = fixture_source(tmp_path)
    monkeypatch.setenv('USERIO_ARCHIVE_RECORDING_HOST', 'server-88')
    class Mixed:
        def list(self):
            return [{**item, 'recording_host': 'server-44'}, item]
        def copy(self, value, destination): source.copy(value, destination)
    publisher = type('Publisher', (), {'messages': [], 'publish': lambda self, message: self.messages.append(message)})()
    ingress = ArchiveIngress(Mixed(), publisher, archive=tmp_path/'archive', state=tmp_path/'state.json',
                             recording_host='server-88', min_free_bytes=0)
    assert ingress.sync_once() == 1


def test_local_archive_source_skips_unfinished_recording(tmp_path):
    local = _copy_fixture_to_local(tmp_path, complete=False)
    assert LocalArchives(local).list() == []


def test_local_archive_source_rejects_wrong_recording_host(tmp_path):
    local = _copy_fixture_to_local(tmp_path, recording_host='server-88')
    ingress = ArchiveIngress(LocalArchives(local), type('Publisher', (), {'publish': lambda *_: None})(),
                             archive=tmp_path/'archive', state=tmp_path/'state.json', min_free_bytes=0)
    assert ingress.sync_once() == 0
    assert list((tmp_path/'archive').iterdir()) == []


def test_local_archive_source_preserves_old_server44_recordings(tmp_path):
    local = _copy_fixture_to_local(tmp_path, recording_host='server-44')
    assert len(LocalArchives(local).list()) == 1


def test_missing_local_archive_source_is_not_created(tmp_path):
    missing = tmp_path / 'not-mounted'
    with pytest.raises(OSError, match='source directory'):
        LocalArchives(missing).list()


def test_call_audio_accepts_configured_recording_host(tmp_path, monkeypatch):
    from universal_userio import call_audio
    local = _copy_fixture_to_local(tmp_path, recording_host='server-88')
    receipt = local / CALL / 'reserve-source.json'
    receipt.write_text(json.dumps({'host': 'server-88', 'fingerprint': 'a' * 64}))
    monkeypatch.setenv('USERIO_ARCHIVE_RECORDING_HOST', 'server-88')
    conv = {'source': 'phone', 'id': 'fixture', 'account_ref': 'phone100', 'peer_id': PEER}
    message = {'source': 'phone', 'conversation_id': 'fixture', 'sender': CALL,
               'message_id': 'agentcall-archive-' + CALL, 'direction': 'system',
               'body': 'Звонок завершён'}
    assert call_audio.recording(conv, message, local, user_id='fixture-user')['complete']


def test_call_audio_accepts_legacy_server44_receipt_when_configured_server88(tmp_path, monkeypatch):
    from universal_userio import call_audio
    local = _copy_fixture_to_local(tmp_path)
    receipt = local / CALL / 'reserve-source.json'
    receipt.write_text(json.dumps({'host': 'server-44', 'fingerprint': 'a' * 64}))
    monkeypatch.setenv('USERIO_ARCHIVE_RECORDING_HOST', 'server-88')
    conv = {'source': 'phone', 'id': 'fixture', 'account_ref': 'phone100', 'peer_id': PEER}
    message = {'source': 'phone', 'conversation_id': 'fixture', 'sender': CALL,
               'message_id': 'agentcall-archive-' + CALL, 'direction': 'system',
               'body': 'Звонок завершён'}
    assert call_audio.recording(conv, message, local, user_id='fixture-user')['complete']


def _native_fixture(root, call_id, account_ref, peer_ref, *, broken=False, rate=8000):
    folder = root / call_id
    folder.mkdir(parents=True)
    peer = {'peerRef': peer_ref}
    if account_ref is not None:
        peer['accountRef'] = account_ref
    manifest = {'callId': call_id, 'complete': True, 'sampleRate': rate,
                'finishedAt': '2026-10-14T00:00:00+00:00', 'peerFields': peer}
    for name, value in [
        ('manifest.json', manifest),
        ('transcript.json', {'callId': call_id, 'tracks': {
            'caller': {'segments': [{'text': 'fixture-only'}]},
            'assistant': {'segments': []}}}),
        ('transcription-job.json', {'callId': call_id, 'status': 'COMPLETE'}),
    ]:
        (folder / name).write_text(json.dumps(value))
    for name in ('transcript.txt', 'timeline.md'):
        (folder / name).write_text('fixture-only')
    for name in ('caller.wav', 'assistant.wav'):
        with wave.open(str(folder / name), 'wb') as audio:
            audio.setparams((1, 2, rate, 0, 'NONE', 'not compressed'))
            audio.writeframes(b'\x01\x00' * 80)
    if broken:
        (folder / 'caller.wav').write_bytes(b'invalid WAV')
    return folder


class _OrderedLocalArchives(LocalArchives):
    """Use actual mounted archive metadata/copy; make fixture ordering explicit."""
    def __init__(self, root, order):
        super().__init__(root)
        self.order = order
        self.copies = []

    def list(self):
        return sorted(super().list(), key=lambda item: self.order.index(item['call_id']))

    def copy(self, item, destination):
        self.copies.append(item['call_id'])
        return super().copy(item, destination)


class _CollectPublisher:
    def __init__(self):
        self.messages = []

    def publish(self, message):
        self.messages.append(message)


def test_mixed_local_archives_import_nonphone_and_isolate_bad_recording(tmp_path, caplog):
    matrix = '11111111-2222-4333-8444-555555555555'
    broken = '22222222-3333-4444-8555-666666666662'
    phone = '33333333-4444-4555-8666-777777777777'
    source_root = tmp_path / 'source'
    _native_fixture(source_root, matrix, 'matrix:fixture', '!synthetic:fixture.invalid', rate=48000)
    _native_fixture(source_root, broken, 'phone100', PEER, broken=True)
    _native_fixture(source_root, phone, 'phone100', PEER)
    source = _OrderedLocalArchives(source_root, [matrix, broken, phone])
    publisher = _CollectPublisher()
    archive, state = tmp_path / 'archive', tmp_path / 'state.json'
    ingress = ArchiveIngress(source, publisher, archive=archive, state=state, min_free_bytes=0)

    assert ingress.sync_once() == 2
    assert (archive / matrix / 'caller.wav').is_file()
    assert not (archive / matrix / 'reserve-source.json').exists()
    assert not (archive / broken).exists()
    assert (archive / phone / 'reserve-source.json').is_file()
    assert [message['message_id'] for message in publisher.messages] == ['agentcall-archive-' + phone]
    assert json.loads(state.read_text())['calls'][matrix]['done'] is True
    assert not list(archive.glob('.reserve44-*'))
    conv = {'id': 'matrix-fixture', 'source': 'matrix:fixture',
            'account_ref': 'matrix:fixture', 'peer_id': '!synthetic:fixture.invalid'}
    event = {'source': conv['source'], 'conversation_id': conv['id'],
             'sender': matrix, 'message_id': 'matrixcall-fixture-ended',
             'direction': 'system', 'body': 'Звонок завершён'}
    assert recording(conv, event, root=archive)['complete']
    assert recording(dict(conv, account_ref='matrix:foreign'), event, root=archive) is None
    assert recording(dict(conv, peer_id='!foreign:fixture.invalid'), event, root=archive) is None
    before = list(source.copies)
    assert ingress.sync_once() == 0
    assert source.copies == before
    assert len(publisher.messages) == 1
    assert sum(broken in row.getMessage() for row in caplog.records) == 1


def test_existing_native_archive_preserved_and_absent_account_is_quiet(tmp_path, caplog):
    native = '11111111-2222-4333-8444-555555555555'
    unbound = '22222222-3333-4444-8555-666666666662'
    source_root = tmp_path / 'source'
    _native_fixture(source_root, native, 'telegram-fixture', '12345')
    _native_fixture(source_root, unbound, None, 'fixture-unbound')
    archive = tmp_path / 'archive'
    prior = _native_fixture(archive, native, 'telegram-fixture', '12345')
    (prior / 'transcript.txt').write_text('existing evidence, not the incoming copy')
    files = {path.name: (path.read_bytes(), path.stat().st_mtime_ns) for path in prior.iterdir()}
    source = _OrderedLocalArchives(source_root, [native, unbound])
    publisher = _CollectPublisher()
    state = tmp_path / 'state.json'
    ingress = ArchiveIngress(source, publisher, archive=archive, state=state, min_free_bytes=0)

    assert ingress.sync_once() == 1
    assert ingress.sync_once() == 0
    assert source.copies == [] and publisher.messages == []
    assert files == {path.name: (path.read_bytes(), path.stat().st_mtime_ns) for path in prior.iterdir()}
    assert not (prior / 'reserve-source.json').exists()
    assert not (archive / unbound).exists()
    saved = json.loads(state.read_text())
    assert saved['calls'][native]['done'] and not saved['calls'][native]['published']
    assert unbound not in saved['calls']
    assert not caplog.records


def test_bad_native_source_is_reconsidered_after_content_changes(tmp_path, caplog):
    native = '11111111-2222-4333-8444-555555555555'
    source_root = tmp_path / 'source'
    folder = _native_fixture(source_root, native, 'matrix:fixture', '!synthetic:fixture.invalid',
                             broken=True)
    source = _OrderedLocalArchives(source_root, [native])
    publisher = _CollectPublisher()
    archive, state = tmp_path / 'archive', tmp_path / 'state.json'
    ingress = ArchiveIngress(source, publisher, archive=archive, state=state, min_free_bytes=0)
    assert ingress.sync_once() == 0
    # Restart creates another ingress instance but reads the same durable state.
    ingress = ArchiveIngress(source, publisher, archive=archive, state=state, min_free_bytes=0)
    assert ingress.sync_once() == 0
    assert source.copies == [native]
    with wave.open(str(folder / 'caller.wav'), 'wb') as audio:
        audio.setparams((1, 2, 8000, 0, 'NONE', 'not compressed'))
        audio.writeframes(b'\x01\x00' * 80)
    assert ingress.sync_once() == 1
    assert source.copies == [native, native]
    assert (archive / native / 'caller.wav').is_file()
    assert publisher.messages == []
    assert sum(native in row.getMessage() for row in caplog.records) == 1


def test_malformed_identity_and_existing_native_collision_do_not_block_phone(tmp_path, caplog):
    collision = '11111111-2222-4333-8444-555555555555'
    malformed = '22222222-3333-4444-8555-666666666662'
    phone = '33333333-4444-4555-8666-777777777777'
    source_root = tmp_path / 'source'
    _native_fixture(source_root, collision, 'matrix:fixture', '!synthetic:fixture.invalid')
    broken = _native_fixture(source_root, malformed, 'telegram-fixture', '12345')
    manifest = json.loads((broken / 'manifest.json').read_text())
    manifest['peerFields'] = ['not', 'a', 'mapping']
    (broken / 'manifest.json').write_text(json.dumps(manifest))
    _native_fixture(source_root, phone, 'phone100', PEER)
    archive = tmp_path / 'archive'
    prior = _native_fixture(archive, collision, 'matrix:foreign', '!foreign:fixture.invalid')
    before = (prior / 'manifest.json').read_bytes()
    source = _OrderedLocalArchives(source_root, [collision, malformed, phone])
    publisher = _CollectPublisher()
    state = tmp_path / 'state.json'
    ingress = ArchiveIngress(source, publisher, archive=archive, state=state, min_free_bytes=0)

    assert ingress.sync_once() == 1
    assert ingress.sync_once() == 0
    assert source.copies == [phone]
    assert (prior / 'manifest.json').read_bytes() == before
    assert not (archive / malformed).exists()
    assert len(publisher.messages) == 1
    assert sum(collision in row.getMessage() for row in caplog.records) == 1
    assert sum(malformed in row.getMessage() for row in caplog.records) == 1
    assert set(json.loads(state.read_text())['calls']) == {phone}


def test_disk_budget_stops_round_before_copying_later_items(tmp_path):
    native = '11111111-2222-4333-8444-555555555555'
    phone = '33333333-4444-4555-8666-777777777777'
    source_root = tmp_path / 'source'
    _native_fixture(source_root, native, 'matrix:fixture', '!synthetic:fixture.invalid')
    _native_fixture(source_root, phone, 'phone100', PEER)
    source = _OrderedLocalArchives(source_root, [native, phone])
    publisher = _CollectPublisher()
    archive = tmp_path / 'archive'
    ingress = ArchiveIngress(source, publisher, archive=archive, state=tmp_path / 'state.json',
                             disk_budget=1, min_free_bytes=0)
    with pytest.raises(OSError, match='disk reserve/budget'):
        ingress.sync_once()
    assert source.copies == [] and publisher.messages == []
    assert not list(archive.iterdir())


def test_archive_changed_during_copy_does_not_block_other_items_and_can_recover(tmp_path, caplog):
    changed = '11111111-2222-4333-8444-555555555555'
    phone = '33333333-4444-4555-8666-777777777777'
    source_root = tmp_path / 'source'
    _native_fixture(source_root, changed, 'telegram-fixture', '12345')
    _native_fixture(source_root, phone, 'phone100', PEER)
    class ChangedOnce(_OrderedLocalArchives):
        def copy(self, item, destination):
            if item['call_id'] == changed and not self.copies:
                self.copies.append(changed)
                raise ValueError('archive changed')
            return super().copy(item, destination)
    source = ChangedOnce(source_root, [changed, phone])
    publisher = _CollectPublisher()
    archive = tmp_path / 'archive'
    ingress = ArchiveIngress(source, publisher, archive=archive, state=tmp_path / 'state.json',
                             min_free_bytes=0)
    assert ingress.sync_once() == 1
    assert not (archive / changed).exists()
    assert ingress.sync_once() == 1
    assert ingress.sync_once() == 0
    assert (archive / changed / 'manifest.json').is_file()
    assert len(publisher.messages) == 1
    assert sum(changed in row.getMessage() for row in caplog.records) == 1


def test_same_size_and_mtime_corrupt_wav_is_rejected_then_repaired(tmp_path, caplog):
    native = '11111111-2222-4333-8444-555555555555'
    source_root = tmp_path / 'source'
    folder = _native_fixture(source_root, native, 'matrix:fixture', '!synthetic:fixture.invalid')
    wav = folder / 'caller.wav'
    original = wav.read_bytes()
    stat = wav.stat()
    class SameStatChange(_OrderedLocalArchives):
        def copy(self, item, destination):
            if not self.copies:
                wav.write_bytes(b'NOPE' + original[4:])
                os.utime(wav, ns=(stat.st_atime_ns, stat.st_mtime_ns))
                assert wav.stat().st_size == stat.st_size
                assert wav.stat().st_mtime_ns == stat.st_mtime_ns
            return super().copy(item, destination)
    source = SameStatChange(source_root, [native])
    publisher = _CollectPublisher()
    archive, state = tmp_path / 'archive', tmp_path / 'state.json'
    ingress = ArchiveIngress(source, publisher, archive=archive, state=state, min_free_bytes=0)
    assert ingress.sync_once() == 0
    assert not (archive / native).exists()
    assert ingress.sync_once() == 0
    assert source.copies == [native]
    # Even though the inexpensive metadata fingerprint stays identical,
    # repairing the invalid header must permit retry on a mounted source.
    wav.write_bytes(original)
    os.utime(wav, ns=(stat.st_atime_ns, stat.st_mtime_ns))
    assert ingress.sync_once() == 1
    assert source.copies == [native, native]
    assert (archive / native / 'caller.wav').read_bytes() == original
    assert publisher.messages == []
    assert sum(native in row.getMessage() for row in caplog.records) == 1


def test_existing_structurally_invalid_native_archive_is_not_overwritten(tmp_path, caplog):
    native = '11111111-2222-4333-8444-555555555555'
    source_root = tmp_path / 'source'
    _native_fixture(source_root, native, 'telegram-fixture', '12345')
    archive = tmp_path / 'archive'
    prior = _native_fixture(archive, native, 'telegram-fixture', '12345', broken=True)
    before = (prior / 'caller.wav').read_bytes()
    source = _OrderedLocalArchives(source_root, [native])
    publisher = _CollectPublisher()
    state = tmp_path / 'state.json'
    ingress = ArchiveIngress(source, publisher, archive=archive, state=state, min_free_bytes=0)
    assert ingress.sync_once() == 0
    assert ingress.sync_once() == 0
    assert source.copies == [] and publisher.messages == []
    assert (prior / 'caller.wav').read_bytes() == before
    assert native not in json.loads(state.read_text())['calls']
    assert sum(native in row.getMessage() for row in caplog.records) == 1


def test_round_is_not_limited_to_eight_native_archives(tmp_path):
    source_root = tmp_path / 'source'
    order = [f'11111111-2222-4333-8444-55555555555{i}' for i in range(9)]
    for call_id in order:
        _native_fixture(source_root, call_id, 'telegram-fixture', '12345')
    source = _OrderedLocalArchives(source_root, order)
    publisher = _CollectPublisher()
    archive = tmp_path / 'archive'
    ingress = ArchiveIngress(source, publisher, archive=archive, state=tmp_path / 'state.json',
                             min_free_bytes=0)
    assert ingress.sync_once() == 9
    assert ingress.sync_once() == 0
    assert source.copies == order and publisher.messages == []
    assert not list(archive.glob('*/reserve-source.json'))


def test_phone_publisher_failure_isolated_and_receipt_retried_without_recopy(tmp_path, caplog):
    first = '11111111-2222-4333-8444-555555555555'
    second = '33333333-4444-4555-8666-777777777777'
    source_root = tmp_path / 'source'
    _native_fixture(source_root, first, 'phone100', PEER)
    _native_fixture(source_root, second, 'phone100', PEER)
    source = _OrderedLocalArchives(source_root, [first, second])
    class Publisher(_CollectPublisher):
        def __init__(self):
            super().__init__()
            self.attempts = []
        def publish(self, message):
            self.attempts.append(message['message_id'])
            if len(self.attempts) == 1:
                raise RuntimeError('fixture ingress response not accepted')
            super().publish(message)
    publisher = Publisher()
    archive, state = tmp_path / 'archive', tmp_path / 'state.json'
    ingress = ArchiveIngress(source, publisher, archive=archive, state=state, min_free_bytes=0)
    assert ingress.sync_once() == 1
    assert not json.loads(state.read_text())['calls'][first]['published']
    assert json.loads(state.read_text())['calls'][second]['published']
    assert ingress.sync_once() == 1
    assert ingress.sync_once() == 0
    assert source.copies == [first, second]
    assert publisher.attempts == ['agentcall-archive-' + first, 'agentcall-archive-' + second,
                                  'agentcall-archive-' + first]
    assert len(publisher.messages) == 2
    assert sum(first in row.getMessage() for row in caplog.records) == 1
