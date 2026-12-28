"""Fast unit<2s/max20s: archive durability and inbox dedup after interruption."""
import hashlib
import io
import json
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
    with pytest.raises(ConnectionError): ingress.sync_once()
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
    with pytest.raises(ValueError,match='source recording'): ingress.sync_once()
    assert not (tmp_path/'archive'/CALL).exists()
    assert list((tmp_path/'archive').iterdir()) == []


def test_existing_foreign_archive_is_preserved(tmp_path):
    source, _, _ = fixture_source(tmp_path)
    folder = tmp_path/'archive'/CALL; folder.mkdir(parents=True)
    (folder/'caller.wav').write_bytes(b'owned by another producer')
    class Publisher:
        def publish(self, message): pytest.fail('collision must not reach inbox')
    ingress = ArchiveIngress(source,Publisher(),archive=tmp_path/'archive',state=tmp_path/'state.json')
    with pytest.raises(ValueError,match='collision'): ingress.sync_once()
    assert (folder/'caller.wav').read_bytes() == b'owned by another producer'
    assert source.copies == 0


def test_partial_tar_does_not_pass_archive_completeness(tmp_path):
    stream = io.BytesIO()
    with tarfile.open(fileobj=stream,mode='w') as tar:
        info = tarfile.TarInfo('manifest.json'); info.size = 2
        tar.addfile(info,io.BytesIO(b'{}'))
    stream.seek(0)
    with pytest.raises(ValueError,match='incomplete'): receive_tar(stream,tmp_path)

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
