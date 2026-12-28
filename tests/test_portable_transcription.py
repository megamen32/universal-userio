"""Portable recordings use the existing durable transcription queue."""
import importlib
import pytest
import json
import sys
import uuid
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'src/universal_userio/voice'))
recording = importlib.import_module('agentcall_recording')
transcribe = importlib.import_module('agentcall_recording_transcribe')


def test_portable_submission_does_not_need_systemd(tmp_path, monkeypatch):
    from universal_userio import container_platform
    rec = recording.CallRecorder(str(uuid.uuid4()), 'incoming', {'peerRef':'fixture'}, tmp_path)
    rec.incoming(b'\x01\x01' * 160)
    manifest = rec.finish()
    monkeypatch.setenv('AGENTCALL_RECORDING_DIRECTORY', str(tmp_path))
    monkeypatch.setenv('USERIO_VOICE_ROLE', 'calls-primary')
    monkeypatch.setattr(container_platform, 'RECORDINGS', tmp_path)
    monkeypatch.setattr(container_platform, 'JOBS', tmp_path / '.container-jobs')
    monkeypatch.setattr(transcribe.subprocess, 'run', lambda *a, **k: (_ for _ in ()).throw(FileNotFoundError('systemctl')))
    receipt = transcribe.submit_transcription(manifest)
    assert receipt['status'] == 'QUEUED'
    queued = container_platform.JOBS / (rec.call_id + '.json')
    assert json.loads(queued.read_text())['status'] == 'QUEUED'
    assert transcribe.submit_transcription(manifest) == receipt

def test_failed_submission_retries_once_and_queues(tmp_path, monkeypatch):
    rec = recording.CallRecorder(str(uuid.uuid4()), 'incoming', {'peerRef':'fixture'}, tmp_path)
    rec.incoming(b'\x01\x01' * 160)
    manifest = rec.finish()
    monkeypatch.setenv('AGENTCALL_RECORDING_DIRECTORY', str(tmp_path))
    monkeypatch.delenv('USERIO_VOICE_ROLE', raising=False)
    attempts = {'count': 0}

    def start(*args, **kwargs):
        attempts['count'] += 1
        if attempts['count'] == 1:
            raise RuntimeError('temporary manager outage')

    monkeypatch.setattr(transcribe.subprocess, 'run', start)
    with pytest.raises(RuntimeError, match='could not be queued'):
        transcribe.submit_transcription(manifest)
    second = transcribe.submit_transcription(manifest)
    assert second['status'] == 'QUEUED'
    assert attempts['count'] == 2

def test_failed_submission_stops_after_bounded_attempts(tmp_path, monkeypatch):
    rec = recording.CallRecorder(str(uuid.uuid4()), 'incoming', {'peerRef':'fixture'}, tmp_path)
    rec.incoming(b'\x01\x01' * 160)
    manifest = rec.finish()
    monkeypatch.setenv('AGENTCALL_RECORDING_DIRECTORY', str(tmp_path))
    monkeypatch.delenv('USERIO_VOICE_ROLE', raising=False)
    attempts = {'count': 0}

    def start(*args, **kwargs):
        attempts['count'] += 1
        raise RuntimeError('manager unavailable')

    monkeypatch.setattr(transcribe.subprocess, 'run', start)
    for _ in range(3):
        with pytest.raises(RuntimeError):
            transcribe.submit_transcription(manifest)
    final = transcribe.submit_transcription(manifest)
    assert final['status'] == 'SUBMIT_FAILED'
    assert final['submitAttempts'] == 3
    assert attempts['count'] == 3

def test_submission_reserves_attempt_before_dispatch(tmp_path, monkeypatch):
    rec = recording.CallRecorder(str(uuid.uuid4()), 'incoming', {'peerRef':'fixture'}, tmp_path)
    rec.incoming(b'\x01\x01' * 160)
    manifest = rec.finish()
    monkeypatch.setenv('AGENTCALL_RECORDING_DIRECTORY', str(tmp_path))
    claim = manifest.parent / 'transcription-job.json'
    nested = []

    def start(job):
        on_disk = json.loads(claim.read_text())
        assert on_disk['status'] == 'QUEUED'
        nested.append(transcribe.submit_transcription(manifest))

    monkeypatch.setattr(transcribe, '_start_transcription', start)
    receipt = transcribe.submit_transcription(manifest)
    assert receipt['status'] == 'QUEUED'
    assert nested == [{'callId': receipt['callId'], 'unit': receipt['unit'],
                       'submitAttempts': 1, 'status': 'QUEUED'}]

def test_dispatch_failure_does_not_overwrite_new_complete_claim(tmp_path, monkeypatch):
    rec = recording.CallRecorder(str(uuid.uuid4()), 'incoming', {'peerRef':'fixture'}, tmp_path)
    rec.incoming(b'\x01\x01' * 160)
    manifest = rec.finish()
    monkeypatch.setenv('AGENTCALL_RECORDING_DIRECTORY', str(tmp_path))

    def start(_job):
        claim = manifest.parent / 'transcription-job.json'
        claim.write_text(json.dumps({'status': 'COMPLETE', 'submitAttempts': 1} ))
        raise RuntimeError('uncertain dispatcher result')

    monkeypatch.setattr(transcribe, '_start_transcription', start)
    with pytest.raises(RuntimeError):
        transcribe.submit_transcription(manifest)
    assert json.loads((manifest.parent / 'transcription-job.json').read_text())['status'] == 'COMPLETE'
