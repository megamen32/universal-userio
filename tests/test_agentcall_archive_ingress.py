"""Fast unit<2s/max20s: archive durability and inbox dedup after interruption."""
import hashlib
import io
import json
import shutil
import tarfile
import wave

import pytest

from universal_userio.agentcall_archive_ingress import ArchiveIngress, FILES, receive_tar
from universal_userio.call_audio import recording

CALL = '22222222-3333-4444-8555-666666666666'
PEER = 'phone:v1:' + 'a'*64


@pytest.fixture(autouse=True)
def synthetic_disk_reserve(monkeypatch):
    # The fixture is synthetic and must not depend on the cloud runner's disk.
    from types import SimpleNamespace
    monkeypatch.setattr(shutil, 'disk_usage', lambda _path: SimpleNamespace(free=64*1024**3))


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


PRIVATE_SENTINEL = 'SYNTHETIC_PRIVATE_PATH_PHONE_TRANSCRIPT_TOKEN_SENTINEL'


def run_one_worker_cycle(monkeypatch, ingress):
    from universal_userio import agentcall_archive_ingress as worker

    class StopAfterCycle(Exception):
        pass

    def stop(_seconds):
        raise StopAfterCycle

    monkeypatch.setenv('USERIO_BEARER_TOKEN', 'synthetic-test-only')
    monkeypatch.setenv('USERIO_ARCHIVE_SSH_HOST', 'fixture.invalid')
    monkeypatch.setattr(worker, 'SSHArchives', lambda *a, **kw: None)
    monkeypatch.setattr(worker, 'UserIOIngressClient', lambda *a, **kw: None)
    monkeypatch.setattr(worker, 'userio_url_from_environment', lambda: 'http://fixture.invalid')
    monkeypatch.setattr(worker, 'ArchiveIngress', lambda *a, **kw: ingress)
    monkeypatch.setattr(worker.time, 'sleep', stop)
    with pytest.raises(StopAfterCycle):
        worker.main()


@pytest.mark.parametrize(('case', 'reason'), [
    ('source-list', 'source_list_rejected'),
    ('source-list-shape', 'source_list_rejected'),
    ('source-item', 'source_item_invalid'),
    ('checkpoint', 'checkpoint_invalid'),
    ('checkpoint-shape', 'checkpoint_invalid'),
    ('timestamp', 'archive_timestamp_invalid'),
    ('timestamp-naive', 'archive_timestamp_invalid'),
    ('scope', 'archive_scope_mismatch'),
    ('transfer-hash', 'archive_changed_during_transfer'),
    ('transfer-rejected', 'source_transfer_rejected'),
    ('transfer-incomplete', 'archive_transfer_incomplete'),
    ('invalid-pcm', 'source_recording_invalid'),
    ('collision', 'archive_collision'),
    ('receipt', 'archive_receipt_invalid'),
    ('receipt-symlink', 'archive_collision'),
    ('imported-invalid', 'imported_recording_invalid'),
    ('publish', 'publish_rejected'),
])
def test_worker_reports_only_static_deferral_reason(tmp_path, monkeypatch, caplog, case, reason):
    source, item, remote = fixture_source(tmp_path)
    archive = tmp_path/'archive'
    checkpoint = tmp_path/'state.json'

    class Publisher:
        def publish(self, _message):
            if case == 'publish':
                raise ValueError(PRIVATE_SENTINEL)
            pytest.fail('invalid or deferred archive must not publish')

    if case == 'source-list':
        def fail_list():
            raise ValueError(PRIVATE_SENTINEL)
        source.list = fail_list
    elif case == 'source-list-shape':
        source.list = lambda: {'unexpected': PRIVATE_SENTINEL}
    elif case == 'source-item':
        item['call_id'] = PRIVATE_SENTINEL
    elif case == 'checkpoint':
        checkpoint.write_text(PRIVATE_SENTINEL)
    elif case == 'checkpoint-shape':
        checkpoint.write_text(json.dumps({'calls': {CALL: {'bytes': PRIVATE_SENTINEL}}}))
    elif case == 'timestamp':
        item['manifest']['finishedAt'] = PRIVATE_SENTINEL
    elif case == 'timestamp-naive':
        item['manifest']['finishedAt'] = '2026-10-14T00:00:00'
    elif case == 'scope':
        item['manifest']['peerFields']['peerRef'] = PRIVATE_SENTINEL
    elif case == 'transfer-hash':
        item['manifest_sha256'] = '0'*64
    elif case == 'transfer-rejected':
        def fail_copy(_item, _destination):
            # A provider error string must not be able to spoof another reason.
            raise ValueError('existing call archive collision; preserve both sources')
        source.copy = fail_copy
    elif case == 'transfer-incomplete':
        def incomplete_copy(_item, destination):
            stream = io.BytesIO()
            with tarfile.open(fileobj=stream, mode='w') as tar:
                info = tarfile.TarInfo('manifest.json'); info.size = 2
                tar.addfile(info, io.BytesIO(b'{}'))
            stream.seek(0)
            receive_tar(stream, destination)
        source.copy = incomplete_copy
    elif case == 'invalid-pcm':
        (remote/'caller.wav').write_bytes(b'broken')
    elif case in {'collision', 'receipt', 'receipt-symlink', 'imported-invalid'}:
        local = archive/CALL
        local.mkdir(parents=True)
        (local/'caller.wav').write_text(PRIVATE_SENTINEL)
        if case == 'receipt':
            (local/'reserve-source.json').write_text(PRIVATE_SENTINEL)
        elif case == 'receipt-symlink':
            unrelated = tmp_path/'unrelated'
            unrelated.write_text(PRIVATE_SENTINEL)
            (local/'reserve-source.json').symlink_to(unrelated)
        elif case == 'imported-invalid':
            (local/'reserve-source.json').write_text(json.dumps({'fingerprint': item['fingerprint']}))
    ingress = ArchiveIngress(source, Publisher(), archive=archive, state=checkpoint)
    run_one_worker_cycle(monkeypatch, ingress)
    messages = [r.getMessage() for r in caplog.records if 'Reserve archive sync deferred' in r.getMessage()]
    assert messages == [f'Reserve archive sync deferred: reason={reason}']
    assert PRIVATE_SENTINEL not in caplog.text and CALL not in caplog.text and PEER not in caplog.text
    assert not any(r.exc_info for r in caplog.records)
    if case in {'collision', 'receipt', 'receipt-symlink', 'imported-invalid'}:
        assert (archive/CALL/'caller.wav').read_text() == PRIVATE_SENTINEL
    if case == 'publish':
        assert json.loads(checkpoint.read_text())['calls'][CALL]['published'] is False
        assert (archive/CALL/'caller.wav').is_file()


def test_unclassified_validation_does_not_expose_exception_class_name(monkeypatch, caplog):
    class Ingress:
        def sync_once(self):
            raise type(PRIVATE_SENTINEL, (ValueError,), {})(PRIVATE_SENTINEL)

    run_one_worker_cycle(monkeypatch, Ingress())
    assert caplog.messages == ['Reserve archive sync deferred: reason=validation_rejected']
    assert PRIVATE_SENTINEL not in caplog.text
    assert not any(r.exc_info for r in caplog.records)


def test_worker_publish_deferral_retries_without_recopy(tmp_path, monkeypatch, caplog):
    source, _, _ = fixture_source(tmp_path)

    class Publisher:
        def __init__(self):
            self.messages = []

        def publish(self, message):
            self.messages.append(message.copy())
            if len(self.messages) == 1:
                raise ValueError(PRIVATE_SENTINEL)

    publisher = Publisher()
    checkpoint = tmp_path/'state.json'
    ingress = ArchiveIngress(source, publisher, archive=tmp_path/'archive', state=checkpoint)
    run_one_worker_cycle(monkeypatch, ingress)
    assert caplog.messages == ['Reserve archive sync deferred: reason=publish_rejected']
    assert json.loads(checkpoint.read_text())['calls'][CALL]['published'] is False
    assert ingress.sync_once() == 1
    assert ingress.sync_once() == 0
    assert source.copies == 1
    assert [m['message_id'] for m in publisher.messages] == ['agentcall-archive-'+CALL]*2
    assert json.loads(checkpoint.read_text())['calls'][CALL]['published'] is True


@pytest.mark.parametrize(('payload', 'limit', 'reason'), [
    (PRIVATE_SENTINEL.encode(), 4096, 'source_metadata_invalid'),
    (b'{}', 4096, 'source_metadata_invalid'),
    (PRIVATE_SENTINEL.encode(), 4, 'source_metadata_limit'),
])
def test_ssh_list_validation_codes_without_network(monkeypatch, payload, limit, reason):
    from universal_userio import agentcall_archive_ingress as worker

    class Process:
        def __init__(self):
            self.stdin = io.BytesIO()
            self.stdout = io.BytesIO(payload)

        def __enter__(self): return self
        def __exit__(self, *_): return False
        def wait(self, timeout=None): return 0
        def poll(self): return 0

    monkeypatch.setattr(worker.subprocess, 'Popen', lambda *a, **kw: Process())
    monkeypatch.setattr(worker, 'MAX_METADATA_BYTES', limit)
    with pytest.raises(worker.ArchiveValidationError) as failure:
        worker.SSHArchives('fixture.invalid').list()
    assert worker.deferred_reason(failure.value).value == reason
    assert PRIVATE_SENTINEL not in str(failure.value)


def test_invalid_tar_member_reports_static_code_without_writing(tmp_path):
    from universal_userio import agentcall_archive_ingress as worker
    stream = io.BytesIO()
    with tarfile.open(fileobj=stream, mode='w') as tar:
        info = tarfile.TarInfo('../'+PRIVATE_SENTINEL); info.size = 2
        tar.addfile(info, io.BytesIO(b'{}'))
    stream.seek(0)
    destination = tmp_path/'destination'
    destination.mkdir()
    with pytest.raises(worker.ArchiveValidationError) as failure:
        worker.receive_tar(stream, destination)
    assert worker.deferred_reason(failure.value).value == 'archive_member_invalid'
    assert PRIVATE_SENTINEL not in str(failure.value)
    assert list(destination.iterdir()) == []
    assert not (tmp_path/PRIVATE_SENTINEL).exists()
