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


def write_manifest_fixture(stream, payload):
    stream.write(payload)
    os.fsync(stream.fileno())
    return len(payload)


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

    def test_selected_reservation_effect_runs_inside_existing_quota_guard(self):
        from contextlib import contextmanager
        from universal_userio.voice import agentcall_recording as recording
        seen = []
        locked = []
        original = recording.archive_guard
        @contextmanager
        def observed_guard(root, extra=0):
            with original(root, extra):
                locked.append(extra)
                try:
                    yield
                finally:
                    locked.pop()
        def archive_track_writer(stream, rate):
            writer = wave.open(stream, "wb")
            writer.setparams((1, 2, rate, 0, "NONE", "not compressed"))
            def finalize(frames, reserved):
                self.assertEqual(os.fstat(stream.fileno()).st_size, reserved)
                writer.close()
                size=44+2*frames
                os.ftruncate(stream.fileno(),size)
                os.fsync(stream.fileno())
                return size
            writer.finish_reserved=finalize
            return writer
        def archive_track_reserve(stream, requested, current, target, rate):
            self.assertEqual(type(stream).__name__, "FileIO")
            self.assertEqual(locked, [target-current])
            self.assertEqual(os.fstat(stream.fileno()).st_size, current)
            self.assertEqual(target, ((requested+recording.RESERVATION-1)
                                    // recording.RESERVATION)*recording.RESERVATION)
            seen.append((requested,current,target,rate))
            os.ftruncate(stream.fileno(), target)
            return target
        core = SimpleNamespace(evaluate=lambda raw: None, archive_track_writer=archive_track_writer,
                               archive_track_reserve=archive_track_reserve, archive_manifest_write=write_manifest_fixture)
        with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION": "rust"}), patch.dict(
                sys.modules, {"_userio_core": core}), patch.object(recording, "archive_guard", observed_guard):
            rec = recording.CallRecorder(str(uuid.uuid4()), "incoming", {}, self.root,
                                          clock=lambda: 0.0, sample_rate=8000)
            rec.incoming(bytes(recording.RESERVATION))
            manifest = json.loads(rec.finish().read_text())
        self.assertTrue(manifest["complete"], manifest["recordingFailure"])
        self.assertEqual(seen, [(44,0,recording.RESERVATION,8000)]*2
                + [(44+recording.RESERVATION,recording.RESERVATION,2*recording.RESERVATION,8000)]*2)
        self.assertEqual(manifest["frames"],
                         {"caller": recording.RESERVATION//2, "assistant": recording.RESERVATION//2})

    def test_selected_reservation_missing_or_wrong_readback_never_uses_python_ftruncate(self):
        from universal_userio.voice import agentcall_recording as recording
        for reserve in (None, lambda *args: args[3]+1):
            call_id = str(uuid.uuid4())
            core = SimpleNamespace(evaluate=lambda raw: None,
                archive_track_writer=lambda *args: self.fail("unverified reservation opened writer"),
                archive_manifest_write=write_manifest_fixture)
            if reserve is not None:
                core.archive_track_reserve = reserve
            with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION": "rust"}), patch.dict(
                    sys.modules, {"_userio_core": core}):
                rec = recording.CallRecorder(call_id, "incoming", {}, self.root,
                                              clock=lambda: 0.0, sample_rate=8000)
                failed = bool(rec.failure)
                created = rec.created
                if rec.created:
                    manifest = json.loads(rec.finish().read_text())
                    self.assertFalse(manifest["complete"])
            self.assertTrue(failed)
            if reserve is None:
                self.assertFalse(created)
            else:
                self.assertEqual((self.root / call_id / "caller.wav").stat().st_size, 0)

    def test_selected_manifest_write_before_replace_and_inside_quota(self):
        from contextlib import contextmanager
        from universal_userio.voice import agentcall_recording as recording
        locked=[]; seen=[]; fail_final=[None]
        original=recording.archive_guard
        @contextmanager
        def guard(root, extra=0):
            with original(root,extra):
                locked.append(extra)
                try:yield
                finally:locked.pop()
        def factory(stream, rate):
            writer=wave.open(stream,"wb")
            writer.setparams((1,2,rate,0,"NONE","not compressed"))
            def finalize(frames,reserved):
                writer.close()
                size=44+2*frames
                os.ftruncate(stream.fileno(),size)
                os.fsync(stream.fileno())
                return size
            writer.finish_reserved=finalize
            return writer
        def reserve(stream, needed, current, target, rate):
            os.ftruncate(stream.fileno(),target)
            return target
        def manifest_write(stream,payload):
            stat=os.fstat(stream.fileno())
            self.assertEqual(type(stream).__name__,"FileIO")
            self.assertEqual(stat.st_mode&0o777,0o600)
            self.assertEqual(stat.st_size,0)
            self.assertEqual(locked,[len(payload)])
            value=json.loads(payload)
            seen.append(value["state"])
            if value["state"]!="recording":
                if fail_final[0]=="partial":
                    stream.write(payload[:4])
                    raise RuntimeError("synthetic temp failure")
                if fail_final[0]=="wrong_receipt":
                    return len(payload)
            stream.write(payload)
            os.fsync(stream.fileno())
            return len(payload)
        core=SimpleNamespace(evaluate=lambda _:None, archive_track_writer=factory,
                             archive_track_reserve=reserve, archive_manifest_write=manifest_write)
        with patch.dict(os.environ,{"USERIO_CORE_READ_VALIDATION":"rust"}), patch.dict(
                sys.modules,{"_userio_core":core}), patch.object(recording,"archive_guard",guard):
            rec=recording.CallRecorder(str(uuid.uuid4()),"outgoing",{},self.root,
                                       clock=lambda:0.0)
            rec.outgoing(b"ab")
            complete=json.loads(rec.finish().read_text())
            self.assertTrue(complete["complete"])
            self.assertEqual(seen,["recording","complete"])
            for mode in ("partial","wrong_receipt"):
                fail_final[0]=mode
                rec=recording.CallRecorder(str(uuid.uuid4()),"outgoing",{},self.root,
                                           clock=lambda:0.0)
                old=(rec.path/"manifest.json").read_bytes()
                rec.outgoing(b"ab")
                with self.assertRaises(RuntimeError):
                    rec.finish()
                self.assertEqual((rec.path/"manifest.json").read_bytes(),old)
                self.assertEqual(list(rec.path.glob(".manifest-*.tmp")),[])
            self.assertEqual(seen,["recording","complete"]*3)

    def test_selected_finalization_consumes_exact_retained_writer_receipt(self):
        from universal_userio.voice.agentcall_recording import CallRecorder, RESERVATION
        finished = []
        rejected = []
        def factory(stream, rate):
            writer = wave.open(stream, "wb")
            writer.setparams((1, 2, rate, 0, "NONE", "not compressed"))
            def finalize(frames, reserved):
                self.assertEqual(os.fstat(stream.fileno()).st_size, reserved)
                finished.append((frames, reserved))
                writer.close()
                size = 44 + 2 * frames
                os.ftruncate(stream.fileno(), size)
                os.fsync(stream.fileno())
                return size
            writer.finish_reserved = finalize
            return writer
        def reserve(stream, needed, current, target, rate):
            os.ftruncate(stream.fileno(), target)
            return target
        core = SimpleNamespace(evaluate=lambda _: None, archive_track_writer=factory,
                               archive_track_reserve=reserve, archive_manifest_write=write_manifest_fixture)
        with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION": "rust"}), patch.dict(
                sys.modules, {"_userio_core": core}):
            rec = CallRecorder(str(uuid.uuid4()), "outgoing", {}, self.root,
                               clock=lambda: 0.0)
            rec.outgoing(b"abcd")
            manifest = json.loads(rec.finish().read_text())
            self.assertTrue(manifest["complete"], manifest["recordingFailure"])
            self.assertEqual(finished, [(2, RESERVATION)] * 2)
            for name in ("caller", "assistant"):
                self.assertEqual((rec.path / (name + ".wav")).stat().st_size, 48)

            def refused_factory(stream, rate):
                writer = factory(stream, rate)
                def stale(frames, reserved):
                    rejected.append((frames, reserved))
                    raise RuntimeError("stale receipt")
                writer.finish_reserved = stale
                return writer
            core.archive_track_writer = refused_factory
            rec = CallRecorder(str(uuid.uuid4()), "outgoing", {}, self.root,
                               clock=lambda: 0.0)
            rec.outgoing(b"ab")
            manifest = json.loads(rec.finish().read_text())
            self.assertFalse(manifest["complete"])
            self.assertEqual(rejected, [(1, RESERVATION)] * 2)
            for name in ("caller", "assistant"):
                self.assertEqual((rec.path / (name + ".wav")).stat().st_size, RESERVATION)

    def test_selected_native_capture_effect_uses_existing_reserved_tracks(self):
        from universal_userio.voice.agentcall_recording import CallRecorder
        calls = []
        clock = [0.0]
        def evaluate(raw):
            self.fail("writer must use fixed native companion, not byte ABI")
        def archive_track_writer(stream, rate):
            self.assertEqual(type(stream).__name__, "FileIO")
            self.assertEqual(stream.tell(), 0)
            self.assertGreaterEqual(os.fstat(stream.fileno()).st_size, 44)
            calls.append(rate)
            writer = wave.open(stream, "wb")
            writer.setparams((1, 2, rate, 0, "NONE", "not compressed"))
            def finalize(frames, reserved):
                self.assertEqual(os.fstat(stream.fileno()).st_size, reserved)
                writer.close()
                size=44+2*frames
                os.ftruncate(stream.fileno(),size)
                os.fsync(stream.fileno())
                return size
            writer.finish_reserved=finalize
            return writer
        def archive_track_reserve(stream, requested, current, target, rate):
            os.ftruncate(stream.fileno(), target)
            return target
        with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION": "rust"}), patch.dict(
                sys.modules, {"_userio_core": SimpleNamespace(evaluate=evaluate,
                archive_track_writer=archive_track_writer, archive_track_reserve=archive_track_reserve, archive_manifest_write=write_manifest_fixture)}):
            rec = CallRecorder(str(uuid.uuid4()), "incoming", {}, self.root,
                               clock=lambda: clock[0], sample_rate=8000)
            clock[0] = 0.001
            rec.incoming(b"\x01\x02" * 2)
            clock[0] = 0.002
            rec.outgoing(b"\x03\x04")
            manifest = json.loads(rec.finish().read_text())
        self.assertEqual(calls, [8000, 8000])
        self.assertTrue(manifest["complete"], manifest["recordingFailure"])
        self.assertEqual(manifest["frames"], {"caller": 17, "assistant": 17})
        for track, expected in (("caller", bytes(16)+b"\x01\x02"*2+bytes(14)),
                                ("assistant", bytes(32)+b"\x03\x04")):
            with wave.open(str(rec.path / (track + ".wav")), "rb") as audio:
                self.assertEqual(audio.readframes(17), expected)
            self.assertEqual((rec.path / (track + ".wav")).stat().st_size, 78)

    def test_missing_selected_native_capture_never_falls_back_to_python_writer(self):
        from universal_userio.voice.agentcall_recording import CallRecorder
        missing_id = str(uuid.uuid4())
        with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION": "rust"}), patch.dict(
                sys.modules, {"_userio_core": SimpleNamespace(evaluate=lambda raw: None)}):
            rec = CallRecorder(missing_id, "incoming", {}, self.root,
                               clock=lambda: 0.0, sample_rate=8000)
        failed = bool(rec.failure)
        created = (self.root / missing_id).exists()
        if rec.created:
            rec.finish()
        self.assertTrue(failed)
        self.assertFalse(created)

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

    def test_native_capture_descriptor_writer_actual_abi(self):
        if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
            self.skipTest("native extension build gate not requested")
        core = importlib.import_module("_userio_core")
        from universal_userio.voice.agentcall_recording import CallRecorder
        with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION":"rust"}):
            rec = CallRecorder(str(uuid.uuid4()), "incoming", {}, self.root,
                               clock=lambda: 0.0, sample_rate=16000)
            self.assertFalse(rec.failure, rec.failure)
            rec.incoming(b"\x07\x08"*2)
            rec.outgoing(b"\x09\x0a")
            manifest = json.loads(rec.finish().read_text())
        self.assertTrue(manifest["complete"], manifest["recordingFailure"])
        self.assertEqual(manifest["frames"], {"caller":2,"assistant":2})
        for track, expected in (("caller",b"\x07\x08"*2), ("assistant",b"\x09\x0a\0\0")):
            path = rec.path / (track + ".wav")
            with wave.open(str(path), "rb") as audio:
                self.assertEqual(audio.readframes(2), expected)
            with path.open("rb", buffering=0) as stream:
                self.assertEqual(core.archive_track_header(stream,16000)["pcm_bytes"],4)
                with self.assertRaises(RuntimeError):
                    core.archive_track_writer(stream,16000)
            before = path.read_bytes()
            with path.open("ab", buffering=0) as stream:
                with self.assertRaises(RuntimeError):
                    core.archive_track_writer(stream,16000)
            self.assertEqual(path.read_bytes(), before)

    def test_native_manifest_write_actual_abi(self):
        if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
            self.skipTest("native extension build gate not requested")
        core=importlib.import_module("_userio_core")
        path=self.folder/"manifest-native.fixture"
        fd=os.open(path,os.O_WRONLY|os.O_CREAT|os.O_EXCL,0o600)
        with os.fdopen(fd,"wb",buffering=0) as stream:
            payload=b'{"schemaVersion":1}\\n'
            for invalid in (b"",bytes(16385)):
                with self.assertRaises(RuntimeError):
                    core.archive_manifest_write(stream,invalid)
                self.assertEqual(os.fstat(stream.fileno()).st_size,0)
            self.assertEqual(core.archive_manifest_write(stream,payload),len(payload))
            with self.assertRaises(RuntimeError):
                core.archive_manifest_write(stream,b"repeat")
        self.assertEqual(path.read_bytes(),payload)

    def test_native_finalize_reserved_descriptor_actual_abi(self):
        if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
            self.skipTest("native extension build gate not requested")
        core = importlib.import_module("_userio_core")
        reservation = 256*1024
        path = self.folder / "finalize.fixture"
        with path.open("xb", buffering=0) as stream:
            core.archive_track_reserve(stream,44,0,reservation,8000)
            writer = core.archive_track_writer(stream,8000)
            writer.writeframesraw(b"ab")
            for expected, extent in ((True,reservation), (0,reservation), (1,2*reservation)):
                with self.assertRaises((ValueError,RuntimeError)):
                    writer.finish_reserved(expected,extent)
                self.assertEqual(os.fstat(stream.fileno()).st_size,reservation)
            self.assertEqual(writer.finish_reserved(1,reservation),46)
            self.assertEqual(os.fstat(stream.fileno()).st_size,46)
            with self.assertRaises(RuntimeError):
                writer.finish_reserved(1,reservation)
            writer.close()
        with wave.open(str(path),"rb") as wav:
            self.assertEqual((wav.getnframes(),wav.readframes(1)),(1,b"ab"))

    def test_native_reservation_descriptor_actual_abi(self):
        if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
            self.skipTest("native extension build gate not requested")
        core = importlib.import_module("_userio_core")
        reservation = 256*1024
        path = self.folder / "reserve.fixture"
        with path.open("xb", buffering=0) as stream:
            self.assertEqual(core.archive_track_reserve(stream,44,0,reservation,8000), reservation)
            self.assertEqual(os.fstat(stream.fileno()).st_size,reservation)
            for args in ((44,0,reservation,8000), (44,reservation,2*reservation,8000),
                         (45,reservation,reservation,8000), (44,reservation,reservation,True)):
                with self.assertRaises((ValueError,RuntimeError)):
                    core.archive_track_reserve(stream,*args)
            self.assertEqual(os.fstat(stream.fileno()).st_size,reservation)
            self.assertEqual(core.archive_track_reserve(
                stream,reservation+44,reservation,2*reservation,8000),2*reservation)
            self.assertEqual(stream.tell(),0)
        with path.open("rb", buffering=0) as stream:
            with self.assertRaises(RuntimeError):
                core.archive_track_reserve(stream,44,2*reservation,reservation,8000)

    def test_native_capture_packet_observation_actual_abi(self):
        if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
            self.skipTest("native extension build gate not requested")
        core = importlib.import_module("_userio_core")
        packet = core.archive_recording_packets
        def frame(kind, payload):
            return bytes([kind]) + len(payload).to_bytes(2, "big") + payload
        a = frame(0x10, b"xy")
        b = frame(0x16, b"")
        nonaudio = frame(3, b"ignored")
        self.assertEqual(packet(b"", a[:1]), (a[:1], []))
        self.assertEqual(packet(a[:1], a[1:] + nonaudio + b + a[:4]),
                         (a[:4], [b"xy", b""]))
        self.assertEqual(packet(a[:4], a[4:]), (b"", [b"xy"]))
        with self.assertRaises(ValueError):
            packet(a, b"")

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
