"""Strict local metadata-only cutover; synthetic WAVs, never private archives."""
import importlib
import json
import os
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch
import uuid
import wave

from universal_userio import call_audio


class ArchiveTrackCore(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.call_id = str(uuid.uuid4())
        self.folder = self.root / self.call_id
        self.folder.mkdir()
        self.conversation = {"id": "fixture", "source": "phone",
                             "account_ref": "fixture-account", "peer_id": "fixture-peer"}
        self.message = {"source": "phone", "conversation_id": "fixture",
                        "sender": self.call_id, "message_id": "fixture-event"}
        self.manifest()
        self.wav("caller")
        self.wav("assistant")

    def manifest(self, rate=8000, complete=True):
        (self.folder / "manifest.json").write_text(json.dumps({
            "callId": self.call_id, "complete": complete, "sampleRate": rate,
            "peerFields": {"accountRef": "fixture-account", "peerRef": "fixture-peer"},
        }))

    def wav(self, name, frames=40, rate=8000, channels=1, width=2, tail=b""):
        path = self.folder / (name + ".wav")
        with wave.open(str(path), "wb") as audio:
            audio.setparams((channels, width, rate, 0, "NONE", "not compressed"))
            audio.writeframes(bytes(frames * channels * width))
        if tail:
            with path.open("ab") as stream:
                stream.write(tail)

    def inspect(self, evaluator):
        with patch.object(call_audio, "_archive_read_evaluator", return_value=evaluator,
                          create=True):
            return (call_audio.recorded_track_bytes(self.call_id, "caller", self.root),
                    call_audio.recording(self.conversation, self.message, self.root))

    def test_selected_native_reader_decodes_header_without_python_wave_or_pcm(self):
        seen = []
        expected = (self.folder / "caller.wav").read_bytes()[:44]
        def evaluate(raw):
            request = json.loads(raw)
            self.assertEqual(request["operation"], "archive.decode_wav_header")
            data = request["input"]
            self.assertEqual(set(data), {"header", "initial_file_bytes", "manifest_rate"})
            self.assertEqual(bytes(data["header"]), expected)
            self.assertEqual(data["initial_file_bytes"], 124)
            seen.append(data["manifest_rate"])
            return json.dumps({"version":1,"request_id":request["request_id"],"ok":True,
                               "result":{"valid":True,"frames":40,"pcm_bytes":80}}).encode()
        with patch.object(call_audio.wave, "open", side_effect=AssertionError("legacy WAV parser invoked")):
            count, recording = self.inspect(evaluate)
        self.assertEqual(count, 80)
        self.assertTrue(recording["complete"])
        self.assertEqual(seen, [None, 8000, 8000])

    def test_selected_companion_owns_existing_held_track_read(self):
        seen = []
        def evaluate(raw):
            self.fail("selected archive descriptor companion must not replay byte ABI")
        def archive_track_header(stream, rate):
            self.assertEqual(type(stream).__name__, "FileIO")
            self.assertFalse(stream.closed)
            self.assertEqual(stream.tell(), 0)
            self.assertEqual(os.fstat(stream.fileno()).st_size, 124)
            seen.append(rate)
            return {"valid": True, "frames": 40, "pcm_bytes": 80}
        with patch.dict(sys.modules, {"_userio_core": SimpleNamespace(
                evaluate=evaluate, archive_track_header=archive_track_header)}):
            count, recording = self.inspect(evaluate)
        self.assertEqual(count, 80)
        self.assertTrue(recording["complete"])
        self.assertEqual(seen, [None, 8000, 8000])

    def test_selected_companion_does_not_replace_outer_name_recheck(self):
        target = self.folder / "caller.wav"
        calls = []
        def evaluate(raw):
            self.fail("unexpected byte ABI")
        def archive_track_header(stream, rate):
            calls.append(rate)
            target.rename(self.folder / "original.wav")
            self.wav("caller")
            return {"valid": True, "frames": 40, "pcm_bytes": 80}
        with patch.dict(sys.modules, {"_userio_core": SimpleNamespace(
                evaluate=evaluate, archive_track_header=archive_track_header)}), patch.object(
                    call_audio, "_archive_read_evaluator", return_value=evaluate):
            self.assertEqual(call_audio.recorded_track_bytes(self.call_id, root=self.root), 0)
        self.assertEqual(calls, [None])

    def test_selected_core_receives_only_metadata_and_drives_both_outer_paths(self):
        seen = []
        def evaluate(raw):
            request = json.loads(raw)
            self.assertEqual(request["operation"], "archive.decode_wav_header")
            self.assertEqual(request["version"], 1)
            seen.append(request["input"])
            return json.dumps({"version": 1, "request_id": request["request_id"], "ok": True,
                               "result": {"valid": True, "frames": 40, "pcm_bytes": 80}}).encode()

        count, recording = self.inspect(evaluate)
        self.assertEqual(count, 80)
        self.assertTrue(recording["complete"])
        self.assertEqual(recording["duration"], 40 / 8000)
        common = {"initial_file_bytes": 124,
                  "header": list((self.folder / "caller.wav").read_bytes()[:44])}
        self.assertEqual(seen, [dict(common, manifest_rate=None),
                                dict(common, manifest_rate=8000),
                                dict(common, manifest_rate=8000)])

    def test_selected_decode_refuses_directory_replaced_during_read(self):
        old = self.root / "retained-fixture"
        def evaluate(raw):
            request = json.loads(raw)
            self.folder.rename(old)
            self.folder.mkdir()
            # A different directory, same ordinary file size. The held fd
            # alone cannot prove the path still publishes that receipt.
            (self.folder / "caller.wav").write_bytes((old / "caller.wav").read_bytes())
            return json.dumps({"version":1,"request_id":request["request_id"],"ok":True,
                               "result":{"valid":True,"frames":40,"pcm_bytes":80}}).encode()
        with patch.object(call_audio, "_archive_read_evaluator", return_value=evaluate):
            self.assertEqual(call_audio.recorded_track_bytes(self.call_id, root=self.root), 0)

    def test_actual_capture_writer_canonical_for_all_supported_rates_and_partial(self):
        import struct
        from universal_userio.voice.agentcall_recording import CallRecorder
        native = importlib.import_module("_userio_core").evaluate if os.environ.get(
            "USERIO_TEST_NATIVE_CORE") == "1" else None
        for rate in (8000, 12000, 16000, 24000, 32000, 44100, 48000):
            for state in ("empty", "complete", "partial"):
                with self.subTest(rate=rate, state=state):
                    call_id = str(uuid.uuid4())
                    rec = CallRecorder(call_id, "incoming",
                                       {"accountRef":"fixture-account","peerRef":"fixture-peer"},
                                       self.root, clock=lambda: 0.0, sample_rate=rate)
                    if state != "empty":
                        rec.incoming(b"\x01\x02" * 4)
                        rec.outgoing(b"\x03\x04" * 4)
                    if state == "partial":
                        rec.fail("fixture")
                    manifest = json.loads(rec.finish().read_text())
                    self.assertEqual(manifest["complete"], state != "partial")
                    frames = 0 if state == "empty" else 4
                    size = 44 + 2 * frames
                    canonical = struct.pack("<4sI4s4sIHHIIHH4sI",
                        b"RIFF",size-8,b"WAVE",b"fmt ",16,1,1,rate,rate*2,2,16,b"data",frames*2)
                    for track in ("caller", "assistant"):
                        path = rec.path / (track + ".wav")
                        with path.open("rb") as stream:
                            self.assertEqual(stream.read(44), canonical)
                        self.assertEqual(path.stat().st_size, size)
                    seen = []
                    def evaluate(raw):
                        request = json.loads(raw)
                        self.assertEqual(request["operation"], "archive.decode_wav_header")
                        data = request["input"]
                        self.assertEqual(bytes(data["header"]), canonical)
                        self.assertEqual(data["initial_file_bytes"], size)
                        seen.append(data["manifest_rate"])
                        if native:
                            return native(raw)
                        return json.dumps({"version":1,"request_id":request["request_id"],"ok":True,
                                           "result":{"valid":True,"frames":frames,"pcm_bytes":2*frames}}).encode()
                    with patch.object(call_audio, "_archive_read_evaluator", return_value=evaluate):
                        self.assertEqual(call_audio.recorded_track_bytes(call_id, root=self.root), 2*frames)
                        result = call_audio.recording(self.conversation,
                            dict(self.message,sender=call_id), self.root)
                        self.assertEqual(result["complete"], state != "partial")
                        self.assertEqual(result["duration"], frames/rate)
                    self.assertEqual(seen, [None, rate, rate])

    def test_selected_core_denial_or_bad_response_never_falls_back(self):
        def response(raw, result):
            request = json.loads(raw)
            return json.dumps({"version": 1, "request_id": request["request_id"], "ok": True,
                               "result": result}).encode()
        for evaluate in (
            lambda raw: response(raw, {"valid": False, "frames": 0, "pcm_bytes": 0}),
            lambda raw: b"{}",
            lambda raw: response(raw, {"valid": True, "frames": 40, "pcm_bytes": 82}),
        ):
            with self.subTest(evaluate=evaluate):
                self.assertEqual(self.inspect(evaluate), (0, None))

    def test_native_reader_refuses_symlink_and_foreign_owned_message_before_decode(self):
        seen = []
        def evaluate(raw):
            seen.append(raw)
            raise AssertionError("unadmitted read must not enter native decoder")
        target = self.folder / "caller.wav"
        outside = self.root / "other.wav"
        target.rename(outside)
        target.symlink_to(outside)
        self.assertEqual(self.inspect(evaluate), (0, None))
        target.unlink()
        outside.rename(target)
        with patch.object(call_audio, "_archive_read_evaluator", return_value=evaluate):
            self.assertIsNone(call_audio.recording(dict(self.conversation, account_ref="foreign"),
                                                   self.message, self.root))
        self.assertEqual(seen, [])


        count, recording = self.inspect(None)
        self.assertEqual((count, recording["complete"]), (80, True))
        self.wav("assistant", frames=41)
        self.assertFalse(self.inspect(None)[1]["complete"])
        self.wav("caller", frames=0)
        self.wav("assistant", frames=0)
        self.assertEqual(self.inspect(None)[0], 0)
        self.assertTrue(self.inspect(None)[1]["complete"])
        self.wav("caller", rate=12000)
        self.assertEqual(self.inspect(None), (80, None))
        self.wav("caller", tail=b"x")
        self.assertEqual(self.inspect(None), (0, None))

    def test_runtime_mode_selects_same_core_and_missing_binding_is_closed(self):
        seen = []
        def evaluate(raw):
            req = json.loads(raw)
            seen.append(req["operation"])
            result = {"valid": True, "frames": 40, "pcm_bytes": 80}
            return json.dumps({"version": 1, "request_id": req["request_id"],
                               "ok": True, "result": result}).encode()
        call_audio._archive_read_evaluator.cache_clear()
        self.addCleanup(call_audio._archive_read_evaluator.cache_clear)
        with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION": "rust"}):
            with patch.dict(sys.modules, {"_userio_core": SimpleNamespace(evaluate=evaluate)}):
                self.assertEqual(call_audio.recorded_track_bytes(self.call_id, root=self.root), 80)
                self.assertTrue(call_audio.recording(self.conversation, self.message, self.root)["complete"])
            self.assertEqual(seen, ["archive.decode_wav_header"] * 3)
            call_audio._archive_read_evaluator.cache_clear()
            with patch.dict(sys.modules, {"_userio_core": None}):
                self.assertEqual(call_audio.recorded_track_bytes(self.call_id, root=self.root), 0)
                self.assertIsNone(call_audio.recording(self.conversation, self.message, self.root))

    def test_native_descriptor_binding_rejects_non_fileio_and_preserves_position(self):
        if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
            self.skipTest("native extension build gate not requested")
        core = importlib.import_module("_userio_core")
        with (self.folder / "caller.wav").open("rb", buffering=0) as stream:
            stream.seek(9)
            self.assertEqual(core.archive_track_header(stream, 8000),
                             {"valid": True, "frames": 40, "pcm_bytes": 80})
            self.assertEqual(stream.tell(), 9)
            self.assertEqual(core.archive_track_header(stream, 12000)["valid"], False)
            for value in (stream.fileno(), str(self.folder / "caller.wav")):
                with self.assertRaises((ValueError, TypeError)):
                    core.archive_track_header(value, 8000)
        with (self.folder / "caller.wav").open("rb") as buffered:
            with self.assertRaises((ValueError, TypeError)):
                core.archive_track_header(buffered, 8000)
        with self.assertRaises((ValueError, TypeError)):
            core.archive_track_header(stream, 8000)

    def test_native_reference_parity_through_actual_archive_readers(self):
        if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
            self.skipTest("native extension build gate not requested")
        core = importlib.import_module("_userio_core")
        cases = (
            (40, 40, 8000, 1, 2, b"", 8000, True),
            (0, 0, 8000, 1, 2, b"", 8000, True),
            (40, 41, 8000, 1, 2, b"", 8000, True),
            (40, 40, 8000, 2, 2, b"", 8000, True),
            (40, 40, 8000, 1, 1, b"", 8000, True),
            (40, 40, 12000, 1, 2, b"", 8000, True),
            (40, 40, 22050, 1, 2, b"", 8000, True),
            (40, 40, 8000, 1, 2, b"x", 8000, True),
            (40, 40, 8000, 1, 2, b"", 8000, False),
            (40, 40, 8000, 1, 2, b"", True, True),
        )
        for a, b, rate, channels, width, tail, manifest_rate, complete in cases:
            with self.subTest(case=(a, b, rate, channels, width, tail, manifest_rate, complete)):
                self.wav("caller", a, rate, channels, width, tail)
                self.wav("assistant", b)
                self.manifest(manifest_rate, complete)
                self.assertEqual(self.inspect(core.evaluate), self.inspect(None))


if __name__ == "__main__":
    unittest.main()
