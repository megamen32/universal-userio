import importlib
import json
import sys
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'src'))
platform = importlib.import_module('universal_userio.container_platform')


def test_worker_requeues_failed_finished_recording_and_completes(tmp_path, monkeypatch):
    recordings = tmp_path / 'recordings'
    jobs = recordings / '.container-jobs'
    call_id = '123e4567-e89b-12d3-a456-426614174000'
    folder = recordings / call_id
    folder.mkdir(parents=True)
    (folder / 'manifest.json').write_text(json.dumps({'callId': call_id, 'complete': True}))
    claim = folder / 'transcription-job.json'
    claim.write_text(json.dumps({'callId': call_id, 'status': 'SUBMIT_FAILED', 'submitAttempts': 1}))
    monkeypatch.setattr(platform, 'RECORDINGS', recordings)
    monkeypatch.setattr(platform, 'JOBS', jobs)
    assert platform.recover_transcription_jobs() == 1
    queue = jobs / f'{call_id}.json'
    assert json.loads(queue.read_text())['status'] == 'QUEUED'
    assert platform.recover_transcription_jobs() == 0

def test_worker_round_runs_recovered_job_once(tmp_path, monkeypatch):
    recordings = tmp_path / 'recordings'
    jobs = recordings / '.container-jobs'
    call_id = '123e4567-e89b-12d3-a456-426614174001'
    folder = recordings / call_id
    folder.mkdir(parents=True)
    (folder / 'manifest.json').write_text(json.dumps({'callId': call_id, 'complete': True}))
    claim = folder / 'transcription-job.json'
    claim.write_text(json.dumps({'callId': call_id, 'status': 'SUBMIT_FAILED'}))
    monkeypatch.setattr(platform, 'RECORDINGS', recordings)
    monkeypatch.setattr(platform, 'JOBS', jobs)

    def run(*args, **kwargs):
        current = json.loads(claim.read_text())
        current['status'] = 'COMPLETE'
        claim.write_text(json.dumps(current))
        return type('Result', (), {'returncode': 0})()

    monkeypatch.setattr(platform.subprocess, 'run', run)
    assert platform.process_transcription_round(100.0, 0.0) == 100.0
    assert json.loads((jobs / f'{call_id}.json').read_text())['status'] == 'COMPLETE'
    assert json.loads(claim.read_text())['status'] == 'COMPLETE'
    assert platform.process_transcription_round(101.0, 160.0) == 160.0

def test_worker_leaves_stale_submitting_without_queue(tmp_path, monkeypatch):
    recordings = tmp_path / 'recordings'
    jobs = recordings / '.container-jobs'
    call_id = '123e4567-e89b-12d3-a456-426614174002'
    folder = recordings / call_id
    folder.mkdir(parents=True)
    (folder / 'manifest.json').write_text(json.dumps({'callId': call_id, 'complete': True}))
    (folder / 'transcription-job.json').write_text(json.dumps({
        'callId': call_id, 'status': 'SUBMITTING', 'submitAttempts': 1}))
    monkeypatch.setattr(platform, 'RECORDINGS', recordings)
    monkeypatch.setattr(platform, 'JOBS', jobs)
    assert platform.recover_transcription_jobs() == 0
    assert not jobs.exists() or not list(jobs.iterdir())

def test_recovery_skips_active_transcript_and_malformed_attempts(tmp_path, monkeypatch):
    recordings = tmp_path / 'recordings'
    jobs = recordings / '.container-jobs'
    for call_id, claim in [
        ('123e4567-e89b-12d3-a456-426614174003', {'status': 'SUBMIT_FAILED', 'submitAttempts': 'bad'}),
        ('123e4567-e89b-12d3-a456-426614174004', {'status': 'SUBMIT_FAILED', 'submitAttempts': 1}),
    ]:
        folder = recordings / call_id
        folder.mkdir(parents=True)
        (folder / 'manifest.json').write_text(json.dumps({'callId': call_id, 'complete': True}))
        (folder / 'transcription-job.json').write_text(json.dumps(claim))
    monkeypatch.setattr(platform, 'RECORDINGS', recordings)
    monkeypatch.setattr(platform, 'JOBS', jobs)
    assert platform.recover_transcription_jobs() == 1


def test_recovery_does_not_replace_existing_complete_queue(tmp_path, monkeypatch):
    recordings = tmp_path / 'recordings'
    jobs = recordings / '.container-jobs'
    call_id = '123e4567-e89b-12d3-a456-426614174005'
    folder = recordings / call_id
    folder.mkdir(parents=True)
    (folder / 'manifest.json').write_text(json.dumps({'callId': call_id, 'complete': True}))
    (folder / 'transcription-job.json').write_text(json.dumps({'status': 'SUBMIT_FAILED', 'submitAttempts': 1}))
    jobs.mkdir()
    queue = jobs / f'{call_id}.json'
    queue.write_text(json.dumps({'id': call_id, 'status': 'COMPLETE'}))
    monkeypatch.setattr(platform, 'RECORDINGS', recordings)
    monkeypatch.setattr(platform, 'JOBS', jobs)
    assert platform.recover_transcription_jobs() == 0
    assert json.loads(queue.read_text())['status'] == 'COMPLETE'

def test_next_scan_at_uses_slow_idle_interval():
    assert platform.next_scan_at(100.0, False) == 160.0
    assert platform.next_scan_at(100.0, True) == 101.0


def test_handover_state_write_only_when_changed(tmp_path):
    path = tmp_path / '.handed.json'
    assert platform._handover_save_state(path, {'a'}) is True
    before = path.stat().st_mtime_ns
    assert platform._handover_save_state(path, {'a'}) is False
    assert path.stat().st_mtime_ns == before
    assert platform._handover_save_state(path, {'a', 'b'}) is True


def test_idle_rounds_scan_once_then_wait_sixty(tmp_path, monkeypatch):
    monkeypatch.setattr(platform, 'RECORDINGS', tmp_path / 'recordings')
    monkeypatch.setattr(platform, 'JOBS', tmp_path / 'jobs')
    calls = {'recover': 0}
    monkeypatch.setattr(platform, 'recover_transcription_jobs', lambda: calls.__setitem__('recover', calls['recover'] + 1) or 0)
    scan_at = 0.0
    for now in range(10):
        scan_at = platform.process_transcription_round(float(now), scan_at)
    assert calls['recover'] == 1
    assert scan_at == 60.0


def test_queued_job_runs_before_next_expensive_scan(tmp_path, monkeypatch):
    recordings = tmp_path / 'recordings'
    jobs = recordings / '.container-jobs'
    jobs.mkdir(parents=True)
    call_id = '123e4567-e89b-12d3-a456-426614174006'
    monkeypatch.setattr(platform, 'RECORDINGS', recordings)
    monkeypatch.setattr(platform, 'JOBS', jobs)
    monkeypatch.setattr(platform, 'recover_transcription_jobs', lambda: 0)
    monkeypatch.setattr(platform.subprocess, 'run', lambda *a, **k: type('Result', (), {'returncode': 0})())
    scan_at = platform.process_transcription_round(0.0, 0.0)
    scan_at = platform.process_transcription_round(1.0, scan_at)
    (jobs / f'{call_id}.json').write_text(json.dumps({'id': call_id, 'status': 'QUEUED'}))
    scan_at = platform.process_transcription_round(2.0, scan_at)
    assert scan_at == 2.0
    assert json.loads((jobs / f'{call_id}.json').read_text())['status'] == 'COMPLETE'

def test_transcriptions_checks_queued_jobs_each_second_and_scans_idle_once(tmp_path, monkeypatch):
    recordings = tmp_path / 'recordings'
    jobs = recordings / '.container-jobs'
    jobs.mkdir(parents=True)
    call_id = '123e4567-e89b-12d3-a456-426614174010'
    queue = jobs / f'{call_id}.json'
    monkeypatch.setattr(platform, 'RECORDINGS', recordings)
    monkeypatch.setattr(platform, 'JOBS', jobs)
    monkeypatch.setattr(platform.signal, 'signal', lambda *a: None)

    clock = {'now': 0.0}
    monkeypatch.setattr(platform.time, 'monotonic', lambda: clock['now'])
    scans = {'count': 0}
    monkeypatch.setattr(platform, 'recover_transcription_jobs',
                        lambda: scans.__setitem__('count', scans['count'] + 1) or 0)
    runs = []
    started_at = []
    monkeypatch.setattr(
        platform.subprocess, 'run',
        lambda args, **kwargs: (started_at.append(clock['now']) or runs.append(args) or type('Result', (), {'returncode': 0})()),
    )

    class StopRounds(Exception):
        pass

    def sleep(seconds):
        clock['now'] += seconds
        if clock['now'] == 5.0:
            queue.write_text(json.dumps({'id': call_id, 'status': 'QUEUED'}))
        if clock['now'] >= 62.0:
            raise StopRounds()

    monkeypatch.setattr(platform.time, 'sleep', sleep)
    try:
        platform.transcriptions()
    except StopRounds:
        pass
    else:
        raise AssertionError('transcriptions did not run until the idle interval')

    assert runs, 'the queued job written at second 5 was not started'
    assert started_at[0] < 7.0
    assert json.loads(queue.read_text())['status'] == 'COMPLETE'
    assert scans['count'] == 2

def test_process_round_uses_agentcall_transcriber_path(tmp_path, monkeypatch):
    recordings = tmp_path / 'recordings'
    jobs = recordings / '.container-jobs'
    jobs.mkdir(parents=True)
    call_id = '123e4567-e89b-12d3-a456-426614174011'
    queue = jobs / f'{call_id}.json'
    queue.write_text(json.dumps({'id': call_id, 'status': 'QUEUED'}))
    monkeypatch.setattr(platform, 'RECORDINGS', recordings)
    monkeypatch.setattr(platform, 'JOBS', jobs)
    seen = []
    monkeypatch.setattr(platform.subprocess, 'run', lambda args, **k: (seen.append(args) or type('Result', (), {'returncode': 0})()))
    platform.process_transcription_round(0.0, 0.0)
    assert seen[0][1] == '/usr/local/lib/agentcall/agentcall_recording_transcribe.py'
