"""Numeric-only timeline projection; no recordings, providers, or file I/O."""
import json
import math
import struct
import unittest
from unittest.mock import patch

from universal_userio.rust_core_binding import CoreBindingError
from universal_userio.voice import agentcall_recording_transcribe as timeline


def bits(value):
    return struct.unpack('>Q', struct.pack('>d', 0.0 if value == 0 else value))[0]


def index_row(start, end, caller, assistant):
    return {"start": bits(start), "end": bits(end), "caller": caller, "assistant": assistant}


def segment(start, end, text, source="provider_segment"):
    return {"start": start, "end": end, "text": text, "timingSource": source}


class ArchiveTimelineCore(unittest.TestCase):
    def setUp(self):
        self.first = segment(1.0, 3.0, "synthetic caller two")
        self.second = segment(0.0, 2.0, "synthetic caller one")
        self.chunk = segment(0.0, 5.0, "synthetic untimed text", "chunk")
        self.reply = segment(2.0, 4.0, "synthetic reply")
        self.tracks = {"caller": {"segments": [self.first, self.chunk, self.second]},
                       "assistant": {"segments": [self.reply]}}
        self.index_rows = [
            index_row(0.0, 1.0, [1], []),
            index_row(1.0, 2.0, [0, 1], []),
            index_row(2.0, 3.0, [0], [0]),
            index_row(3.0, 4.0, [], [0]),
        ]
        self.expected = [
            dict(start=0.0, end=1.0, overlap=False, caller=[self.second], assistant=[]),
            dict(start=1.0, end=2.0, overlap=False, caller=[self.first, self.second], assistant=[]),
            dict(start=2.0, end=3.0, overlap=True, caller=[self.first], assistant=[self.reply]),
            dict(start=3.0, end=4.0, overlap=False, caller=[], assistant=[self.reply]),
        ]

    def evaluator(self, result, seen):
        def evaluate(raw):
            request = json.loads(raw)
            seen.append(request)
            return json.dumps({"version": 1, "request_id": request["request_id"],
                               "ok": True, "result": result}).encode()
        return evaluate

    def test_python_and_selected_core_project_same_original_segments(self):
        with patch.object(timeline, "_timeline_read_evaluator", return_value=None, create=True):
            self.assertEqual(timeline.timeline_rows(self.tracks), self.expected)
        seen = []
        with patch.object(timeline, "_timeline_read_evaluator", return_value=self.evaluator(
                {"rows": self.index_rows}, seen), create=True):
            self.assertEqual(timeline.timeline_rows(self.tracks), self.expected)
        self.assertEqual(len(seen), 1)
        self.assertEqual(seen[0]["operation"], "archive.timeline_rows")
        self.assertEqual(seen[0]["input"], {"caller": [[bits(1.0), bits(3.0)], [bits(0.0), bits(2.0)]],
                                             "assistant": [[bits(2.0), bits(4.0)]]})
        self.assertNotIn("synthetic", json.dumps(seen[0]))

    def test_selected_core_failure_or_malformed_indices_never_fall_back(self):
        invalid = {"rows": [index_row(0.0, 1.0, [99], [])]}
        missing = {"rows": self.index_rows[:-1]}
        gap = {"rows": [self.index_rows[0], *self.index_rows[2:]]}
        wrong_membership = {"rows": [dict(self.index_rows[0], caller=[0]), *self.index_rows[1:]]}
        for evaluate in (self.evaluator(invalid, []), self.evaluator(missing, []),
                         self.evaluator(gap, []), self.evaluator(wrong_membership, []),
                         self.evaluator({"rows": []}, []), lambda raw: b"invalid"):
            with patch.object(timeline, "_timeline_read_evaluator", return_value=evaluate, create=True):
                with self.assertRaises(CoreBindingError):
                    timeline.timeline_rows(self.tracks)

    def test_adjacent_floats_keep_exact_boundaries(self):
        adjacent = math.nextafter(1.0, 2.0)
        caller = segment(1.0, adjacent, "synthetic narrow segment")
        assistant = segment(adjacent, 2.0, "synthetic adjacent reply")
        tracks = {"caller": {"segments": [caller]}, "assistant": {"segments": [assistant]}}
        rows = {"rows": [index_row(1.0, adjacent, [0], []), index_row(adjacent, 2.0, [], [0])]}
        with patch.object(timeline, "_timeline_read_evaluator", return_value=None):
            expected = timeline.timeline_rows(tracks)
        with patch.object(timeline, "_timeline_read_evaluator", return_value=self.evaluator(rows, [])):
            self.assertEqual(timeline.timeline_rows(tracks), expected)
        self.assertEqual(expected[0]['end'], adjacent)
        self.assertFalse(any(row['overlap'] for row in expected))

    def test_signed_zero_uses_original_python_boundary_value(self):
        caller = segment(-0.0, 1.0, "synthetic zero")
        assistant = segment(0.0, 0.5, "synthetic zero peer")
        tracks = {"caller": {"segments": [caller]}, "assistant": {"segments": [assistant]}}
        rows = {"rows": [index_row(0.0, 0.5, [0], [0]), index_row(0.5, 1.0, [0], [])]}
        with patch.object(timeline, "_timeline_read_evaluator", return_value=None):
            expected = timeline.timeline_rows(tracks)
        seen=[]
        with patch.object(timeline, "_timeline_read_evaluator", return_value=self.evaluator(rows, seen)):
            actual = timeline.timeline_rows(tracks)
        self.assertEqual(actual, expected)
        self.assertEqual(math.copysign(1.0, actual[0]['start']), math.copysign(1.0, expected[0]['start']))
        self.assertEqual(seen[0]['input']['caller'][0][0], 0)
        self.assertTrue(actual[0]['overlap'])

    def test_chunk_only_has_no_speech_intervals(self):
        seen = []
        with patch.object(timeline, "_timeline_read_evaluator", return_value=self.evaluator(
                {"rows": []}, seen), create=True):
            self.assertEqual(timeline.timeline_rows({"caller": {"segments": [self.chunk]}}), [])
        self.assertEqual(seen[0]["input"], {"caller": [], "assistant": []})


if __name__ == "__main__":
    unittest.main()
