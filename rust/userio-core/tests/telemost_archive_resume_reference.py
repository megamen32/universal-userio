"""Run actual Meetings._archive with only synthetic WAV/ASR/emit boundaries."""
import ast
import copy
import hashlib
import io
import os
from pathlib import Path
import tempfile
import types
import unittest
from unittest.mock import patch
import wave
import sys

ROOT = Path(__file__).resolve().parents[3]
SOURCE = ROOT / "src/universal_userio/telemost/meetings.py"
MEETING = "00000000-0000-0000-0000-0000000000ab"
OWNER = "fixture-owner"
BYTES_PER_SECOND = 32000
PREFIX = b"\x01\x02" * 16000
TAIL = b"\x03\x04" * 16000
OLD_FRAGMENT = {"offset": 0, "text": "fixture live prefix", "live": True}


def pcm_evidence(pcm):
    return len(pcm), hashlib.sha256(pcm).hexdigest()


def wave_bytes(pcm):
    sink = io.BytesIO()
    with wave.open(sink, "wb") as audio:
        audio.setnchannels(1)
        audio.setsampwidth(2)
        audio.setframerate(16000)
        audio.writeframes(pcm)
    return sink.getvalue()


def invoke(cursor, *, tail=TAIL, selected=None, evaluate=None, prior_file=None):
    data = wave_bytes(PREFIX + tail)
    record = {
        "id": MEETING, "owner": OWNER, "status": "recorded",
        "tracks": [{"index": 1, "filename": "track-1.wav", "bytes": len(data),
                    "sha256": hashlib.sha256(data).hexdigest(),
                    "pending_offset": cursor, "transcripts": [copy.deepcopy(OLD_FRAGMENT)]}],
    }
    calls, emissions, saved, remote, core_calls = [], [], [], [], []
    def asr(wav, mime, *, diarize):
        assert mime == "audio/wav" and diarize is True
        with wave.open(io.BytesIO(wav), "rb") as audio:
            assert (audio.getnchannels(), audio.getsampwidth(), audio.getframerate()) == (1, 2, 16000)
            calls.append(pcm_evidence(audio.readframes(audio.getnframes())))
        return {"transcript": "fixture tail", "diarization": {"speaker_text": "fixture speaker"}}
    def core(marker, operation, payload):
        assert marker is selected and selected is not None
        core_calls.append((operation, copy.deepcopy(payload)))
        return evaluate(operation, payload)
    fake_media = types.ModuleType("telemost_archive_fixture.messenger_max_media")
    fake_media.transcribe = asr
    package = types.ModuleType("telemost_archive_fixture")
    package.__path__ = []
    package.messenger_max_media = fake_media
    scope = {
        "__package__": "telemost_archive_fixture.telemost", "__name__": "fixture",
        "hashlib": hashlib, "io": io, "os": os, "wave": wave,
        "BYTES_PER_SECOND": BYTES_PER_SECOND, "ARCHIVE_CHUNK_SECONDS": 120,
        "configured_read_evaluator": lambda: selected, "evaluate_result": core,
    }
    source = ast.parse(SOURCE.read_text())
    cls = next(item for item in source.body if isinstance(item, ast.ClassDef) and item.name == "Meetings")
    method = next(item for item in cls.body if isinstance(item, ast.FunctionDef) and item.name == "_archive")
    exec(compile(ast.Module(body=[method], type_ignores=[]), str(SOURCE), "exec"), scope)
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        meeting_dir = root / MEETING
        meeting_dir.mkdir()
        final = meeting_dir / "track-1.wav"
        if prior_file is not None:
            final.write_bytes(prior_file)
        class Fixture:
            def __init__(self):
                self.root = root
            def _remote(self, payload, output):
                remote.append(payload)
                assert payload == {"op": "audio", "id": MEETING, "owner": OWNER, "index": 1}
                output.write(data)
            def _save(self, record):
                saved.append(copy.deepcopy(record))
            def _emit(self, record, body, key):
                emissions.append(key)
        with patch.dict(sys.modules, {"telemost_archive_fixture": package,
                                      "telemost_archive_fixture.messenger_max_media": fake_media}):
            scope["_archive"](Fixture(), record)
        final_bytes = final.read_bytes() if final.exists() else None
        partial = final.with_suffix(".part").exists()
    return types.SimpleNamespace(track=record["tracks"][0], calls=calls, emissions=emissions,
                                 saved=saved, remote=remote, core_calls=core_calls,
                                 final_bytes=final_bytes, partial=partial, wav=data)


class ArchiveResume(unittest.TestCase):
    def assert_only_tail(self, observed):
        self.assertEqual(observed.calls, [pcm_evidence(TAIL)])
        self.assertEqual(observed.track["pending_offset"], len(PREFIX) + len(TAIL))
        self.assertEqual(observed.track["transcripts"][0], OLD_FRAGMENT)
        self.assertEqual([x["offset"] for x in observed.track["transcripts"]], [0, 1])
        self.assertEqual(observed.emissions, ["transcript-1-1", "completed"])
        self.assertEqual(observed.track["transcription_status"], "ready")
        self.assertEqual(pcm_evidence(observed.final_bytes), pcm_evidence(observed.wav))
        self.assertFalse(observed.partial)
    def test_explicit_rollback_seeks_past_saved_live_prefix(self):
        observed = invoke(len(PREFIX))
        self.assert_only_tail(observed)
        self.assertEqual(observed.core_calls, [])
    def test_selected_native_core_receives_only_cursor_and_frame_count(self):
        def evaluate(operation, payload):
            self.assertEqual(operation, "telemost.plan_archive_resume")
            self.assertEqual(payload, {"pending_offset": len(PREFIX), "total_frames": 32000})
            return {"start_frame": 16000}
        observed = invoke(len(PREFIX), selected=object(), evaluate=evaluate)
        self.assert_only_tail(observed)
        self.assertEqual(len(observed.core_calls), 1)
    def test_resume_at_exact_end_does_not_repeat_any_audio(self):
        end = len(PREFIX) + len(TAIL)
        observed = invoke(end)
        self.assertEqual(observed.calls, [])
        self.assertEqual(observed.track["pending_offset"], end)
        self.assertEqual(observed.track["transcripts"], [OLD_FRAGMENT])
        self.assertEqual(observed.emissions, ["completed"])
        self.assertEqual(observed.track["transcription_status"], "ready")
    def test_resumes_multiple_chunks_without_skipping_or_duplicating_frames(self):
        first = b"\x09\x0a" * 16000 * 120
        last = b"\x0b\x0c" * 16000
        observed = invoke(len(PREFIX), tail=first+last)
        self.assertEqual(observed.calls, [pcm_evidence(first),pcm_evidence(last)])
        self.assertEqual(observed.track["pending_offset"], len(PREFIX)+len(first)+len(last))
        self.assertEqual([x["offset"] for x in observed.track["transcripts"]], [0,1,121])
        self.assertEqual(observed.emissions, ["transcript-1-1","transcript-1-121","completed"])
    def assert_refused(self, observed, cursor):
        self.assertEqual(observed.calls, [])
        self.assertEqual(observed.emissions, ["completed"])
        self.assertEqual(observed.track["pending_offset"], cursor)
        self.assertEqual(observed.track["transcripts"], [OLD_FRAGMENT])
        self.assertNotIn("archived", observed.track)
        self.assertEqual(observed.track["transcription_status"], "failed")
        self.assertEqual(observed.final_bytes, b"prior fixture archive")
        self.assertFalse(observed.partial)
    def test_negative_odd_and_out_of_bounds_cursor_refuse_before_publish(self):
        for cursor in (-2,1,len(PREFIX)+len(TAIL)+2):
            with self.subTest(cursor=cursor):
                self.assert_refused(invoke(cursor,prior_file=b"prior fixture archive"),cursor)
    def test_selected_invalid_result_does_not_fall_back_or_publish(self):
        for result in ({},{"start_frame":True},{"start_frame":0},{"start_frame":16000,"extra":1}):
            with self.subTest(result=result):
                observed=invoke(len(PREFIX),selected=object(),evaluate=lambda *args:result,
                                prior_file=b"prior fixture archive")
                self.assert_refused(observed,len(PREFIX))
                self.assertEqual(len(observed.core_calls),1)

if __name__ == "__main__":
    unittest.main()
