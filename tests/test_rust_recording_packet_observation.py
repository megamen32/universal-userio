from unittest import TestCase
from unittest.mock import patch
from types import SimpleNamespace
import json
import os
from pathlib import Path
import tempfile
import sys
import uuid
import wave

from universal_userio.voice.agentcall_recording import CallRecorder, RecordingWriter


def frame(kind, payload):
    return bytes([kind]) + len(payload).to_bytes(2, "big") + payload


def reserve_fixture(stream, required, expected, target, rate):
    assert os.fstat(stream.fileno()).st_size == expected
    os.ftruncate(stream.fileno(), target)
    return target


def write_manifest_fixture(stream, payload):
    stream.write(payload)
    os.fsync(stream.fileno())
    return len(payload)


class SelectedRecordingPacketObservation(TestCase):
    def test_selected_parser_only_observes_accepted_writes_and_retains_fragments(self):
        audio = frame(0x10, b"ab")
        mixed = frame(0x04, b"end") + frame(0x16, b"cd")
        tail = frame(0x11, b"ef")[:4]
        calls = []
        sent = []
        failures = []

        def observe(pending, chunk):
            calls.append((pending, chunk))
            if (pending, chunk) == (b"", audio[:2]):
                return audio[:2], []
            if (pending, chunk) == (audio[:2], audio[2:] + mixed + tail):
                return tail, [b"ab", b"cd"]
            self.fail("unaccepted or unexpected chunk reached selected parser")

        def factory(stream, rate):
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

        class Writer:
            def write(self, data):
                if data == b"refused":
                    raise BrokenPipeError()
                sent.append(data)

        core = SimpleNamespace(evaluate=lambda _: self.fail("not a JSON envelope"),
                               archive_track_writer=factory,
                               archive_track_reserve=reserve_fixture,
                               archive_manifest_write=write_manifest_fixture,
                               archive_recording_packets=observe)
        with tempfile.TemporaryDirectory() as directory, patch.dict(
                os.environ, {"USERIO_CORE_READ_VALIDATION": "rust"}), patch.dict(
                    sys.modules, {"_userio_core": core}):
            rec = CallRecorder(str(uuid.uuid4()), "outgoing", {}, Path(directory),
                               clock=lambda: 0.0)
            wrapper = RecordingWriter(Writer(), rec, lambda: failures.append(rec.failure))
            wrapper.write(audio[:2])
            self.assertEqual(rec.samples["assistant"], 0)
            wrapper.write(audio[2:] + mixed + tail)
            self.assertEqual(rec.samples["assistant"], 2)
            with self.assertRaises(BrokenPipeError):
                wrapper.write(b"refused")
            self.assertEqual(rec.samples["assistant"], 2)
            wrapper.finish()
            result = json.loads(rec.finish().read_text())
            self.assertFalse(result["complete"])
            self.assertEqual(result["recordedFrames"]["assistant"], 2)
            self.assertTrue(failures)
            with wave.open(str(rec.path / "assistant.wav"), "rb") as wav:
                self.assertEqual(wav.readframes(2), b"abcd")
        self.assertEqual(calls, [(b"", audio[:2]), (audio[:2], audio[2:] + mixed + tail)])
        self.assertEqual(sent, [audio[:2], audio[2:] + mixed + tail])

    def test_missing_selected_parser_keeps_accepted_delivery_but_never_records_pcm(self):
        def factory(stream, rate):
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

        sent = []
        failures = []
        writer = SimpleNamespace(write=sent.append)
        core = SimpleNamespace(evaluate=lambda _: None, archive_track_writer=factory,
                               archive_track_reserve=reserve_fixture, archive_manifest_write=write_manifest_fixture)
        with tempfile.TemporaryDirectory() as directory, patch.dict(
                os.environ, {"USERIO_CORE_READ_VALIDATION": "rust"}), patch.dict(
                    sys.modules, {"_userio_core": core}):
            rec = CallRecorder(str(uuid.uuid4()), "outgoing", {}, Path(directory),
                               clock=lambda: 0.0)
            wrapper = RecordingWriter(writer, rec, lambda: failures.append(rec.failure))
            chunk = frame(0x10, b"ab")
            wrapper.write(chunk)
            wrapper.finish()
            result = json.loads(rec.finish().read_text())
            self.assertFalse(result["complete"])
            self.assertEqual(result["recordedFrames"]["assistant"], 0)
            self.assertEqual(sent, [chunk])
            self.assertTrue(failures)
