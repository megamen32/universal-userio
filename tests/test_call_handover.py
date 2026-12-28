
from __future__ import annotations

import json
import os
from pathlib import Path
import wave

from universal_userio import container_platform
from universal_userio.agentcall_archive_ingress import ArchiveIngress, LocalArchives

CALL = '11111111-2222-4333-8444-555555555555'
PEER = 'phone:v1:' + 'a' * 64


def _recording(root: Path, call_id=CALL, *, complete=True, job='COMPLETE', valid=True):
    folder = root / call_id
    folder.mkdir(parents=True)
    manifest = {
        'callId': call_id, 'complete': complete,
        'finishedAt': '2026-12-28T00:00:00+00:00',
        'peerFields': {'accountRef': 'phone100', 'peerRef': PEER, 'peerLabel': 'test'},
    }
    (folder / 'manifest.json').write_text(json.dumps(manifest))
    (folder / 'transcription-job.json').write_text(json.dumps({'callId': call_id, 'status': job}))
    (folder / 'transcript.json').write_text(json.dumps({
        'callId': call_id,
        'tracks': {'caller': {'segments': [{'text': 'hi'}]},
                   'assistant': {'segments': [{'text': 'hello'}]}},
    }))
    (folder / 'transcript.txt').write_text('hi')
    (folder / 'timeline.md').write_text('timeline')
    for name in ('caller.wav', 'assistant.wav'):
        with wave.open(str(folder / name), 'wb') as audio:
            audio.setparams((1, 2, 8000, 0, 'NONE', 'not compressed'))
            audio.writeframes(b'\x01\x00' * 800)
    return folder


def _free_disk(monkeypatch):
    monkeypatch.setattr(container_platform, 'HANDOVER_MIN_FREE', 0)


def test_handover_skips_unfinished_and_hands_one_finished(tmp_path, monkeypatch):
    _free_disk(monkeypatch)
    source = tmp_path / 'source'; target = tmp_path / 'target'
    source.mkdir(); target.mkdir()
    _recording(source, '11111111-2222-4333-8444-555555555555', complete=False)
    _recording(source, '22222222-3333-4444-8555-666666666666')
    assert container_platform.hand_over_finished(source, target, os.getuid(), os.getgid()) == 1
    assert not (target / '11111111-2222-4333-8444-555555555555').exists()
    assert (target / '22222222-3333-4444-8555-666666666666').is_dir()


def test_handover_crash_before_rename_leaves_no_visible_copy(tmp_path, monkeypatch):
    _free_disk(monkeypatch)
    source = tmp_path / 'source'; target = tmp_path / 'target'
    source.mkdir(); target.mkdir()
    _recording(source)
    original = container_platform.os.replace
    def crash(src, dst):
        if str(dst).endswith(CALL):
            raise OSError('simulated crash')
        return original(src, dst)
    monkeypatch.setattr(container_platform.os, 'replace', crash)
    assert container_platform.hand_over_finished(source, target, os.getuid(), os.getgid()) == 0
    assert not (target / CALL).exists()
    assert not (target / ('.' + CALL + '.tmp')).exists()


def test_broken_recording_does_not_stop_next_one(tmp_path, monkeypatch):
    _free_disk(monkeypatch)
    source = tmp_path / 'source'; target = tmp_path / 'target'
    source.mkdir(); target.mkdir()
    broken = _recording(source, '11111111-2222-4333-8444-555555555555')
    (broken / 'manifest.json').write_text('{broken')
    _recording(source, '22222222-3333-4444-8555-666666666666')
    assert container_platform.hand_over_finished(source, target, os.getuid(), os.getgid()) == 1
    assert not (target / '11111111-2222-4333-8444-555555555555').exists()
    assert (target / '22222222-3333-4444-8555-666666666666').is_dir()


def test_removed_copy_is_not_handed_over_again(tmp_path, monkeypatch):
    _free_disk(monkeypatch)
    source = tmp_path / 'source'; target = tmp_path / 'target'
    source.mkdir(); target.mkdir()
    _recording(source)
    assert container_platform.hand_over_finished(source, target, os.getuid(), os.getgid()) == 1
    old = (target / CALL).stat().st_mtime - 8 * 24 * 60 * 60
    os.utime(target / CALL, (old, old))
    assert container_platform.hand_over_finished(source, target, os.getuid(), os.getgid()) == 0
    assert not (target / CALL).exists()


def test_handover_then_local_archive_ingress_publishes_once(tmp_path, monkeypatch):
    _free_disk(monkeypatch)
    source = tmp_path / 'source'; target = tmp_path / 'target'
    source.mkdir(); target.mkdir()
    _recording(source)
    assert container_platform.hand_over_finished(source, target, os.getuid(), os.getgid()) == 1
    class Publisher:
        def __init__(self): self.messages = []
        def publish(self, message): self.messages.append(message)
    publisher = Publisher()
    ingress = ArchiveIngress(
        LocalArchives(target), publisher, archive=tmp_path / 'archive',
        state=tmp_path / 'state.json', min_free_bytes=0,
    )
    assert ingress.sync_once() == 1
    assert ingress.sync_once() == 0
    assert len(publisher.messages) == 1

