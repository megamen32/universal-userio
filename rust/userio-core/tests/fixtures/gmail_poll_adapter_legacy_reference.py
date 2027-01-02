"""Execute existing HimalayaReader.poll with a strictly fictional transport.

_run is replaced before any call. No binary, provider, credentials or email
data is accessed; the real poll and plain-text _read shaping are exercised.
"""
import importlib.util
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[4]
spec = importlib.util.spec_from_file_location(
    "fixture_gmail_module", ROOT / "src/universal_userio/channels/gmail.py"
)
gmail = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = gmail
spec.loader.exec_module(gmail)


class Fixture:
    def __init__(self, uids, *, snapshot_size=100, deleted=(), ids=None,
                 bad=None):
        self.uids = uids
        self.deleted = set(deleted)
        self.ids = ids or {}
        self.bad = bad
        self.calls = []
        self.reader = gmail.HimalayaReader("not-a-real-binary", "fixture",
                                           snapshot_size=snapshot_size,
                                           mailbox_address="fixture@example.invalid")
        self.reader._run = self.run

    def run(self, *args):
        if "search" in args:
            self.calls.append(("snapshot",))
            return {"uid_mode": self.bad != "sequence", "ids": [{"id": uid} for uid in self.uids]}
        if "fetch" in args:
            requested = [int(x) for x in args[-1].split(",")]
            self.calls.append(("envelopes", requested))
            rows = [{"uid": uid, "envelope": {
                "message_id": self.ids.get(uid, f"<m{uid}>"), "from": ["Fixture <sender@example.invalid>"],
                "subject": " Subject ", "in_reply_to": " <parent@example.invalid>",
            }} for uid in reversed(requested) if uid not in self.deleted]
            if self.bad == "unexpected":
                rows.append({"uid": 99, "envelope": {}})
            if self.bad == "duplicate" and rows:
                rows.append(rows[0])
            return {"messages": rows}
        if "read" in args:
            uid = int(args[-1])
            self.calls.append(("body", uid))
            if self.bad == "body" and uid == 3:
                raise RuntimeError("fixture body failure")
            return {"parts": [{"body": f"body-{uid}"}], "text_body": [0]}
        raise AssertionError("unexpected fictional call")


def result(reader, cursor, **kwargs):
    rows, next_cursor = reader.poll(cursor, **kwargs)
    return [m.message_id for m in rows], next_cursor


def refuses(fixture, cursor, reason):
    try:
        fixture.reader.poll(cursor)
    except RuntimeError as err:
        assert reason in str(err), err
    else:
        raise AssertionError("expected refusal")
    assert not any(c[0] == "body" for c in fixture.calls)


def main():
    f = Fixture([1, 2, 3], ids={1: "<durable-anchor>"})
    assert result(f.reader, "deleted-cursor", limit=10,
                  known_message_ids={" <durable-anchor>"}) == (["m2", "m3"], "m3")
    assert f.calls == [("snapshot",), ("envelopes", [3]), ("envelopes", [2, 1]),
                       ("body", 2), ("body", 3)]
    f = Fixture([1, 2, 3, 4])
    assert result(f.reader, "m1", limit=10, known_message_ids={"m3"}) == (
        ["m2", "m4"], "m4")
    assert f.calls == [("snapshot",), ("envelopes", [4]), ("envelopes", [3, 2, 1]),
                       ("body", 2), ("body", 4)]
    f.calls.clear()
    assert result(f.reader, "m4", limit=10, known_message_ids={"m2", "m3", "m4"}) == (
        [], "m4")
    assert f.calls == [("snapshot",), ("envelopes", [4])]
    f = Fixture([1, 2, 3, 4])
    assert result(f.reader, "m1", limit=1, known_message_ids={"m3"}) == (["m2"], "m2")
    assert result(f.reader, "m2", limit=1, known_message_ids={"m2", "m3"}) == (["m4"], "m4")
    f = Fixture([1, 2, 3, 4])
    assert result(f.reader, "expunged", limit=10, known_message_ids={"m3", "m1"}) == (
        ["m4"], "m4")
    assert f.calls == [("snapshot",), ("envelopes", [4]), ("envelopes", [3, 2, 1]),
                       ("body", 4)]
    f = Fixture([1, 2])
    old_clock = gmail.time.monotonic
    ticks = iter([0.0, 0.0, 45.0])
    gmail.time.monotonic = lambda: next(ticks)
    try:
        try:
            f.reader.poll("m1", known_message_ids={"m2"})
        except RuntimeError as err:
            assert "exceeded its time budget" in str(err), err
        else:
            raise AssertionError("known row must not complete a timed-out cursor scan")
    finally:
        gmail.time.monotonic = old_clock
    assert f.calls == [("snapshot",), ("envelopes", [2])]
    f = Fixture(list(range(1, 15)) + [14], snapshot_size=12)
    assert result(f.reader, None, limit=2) == (["m3", "m4"], "m4")
    assert f.calls == [("snapshot",), ("envelopes", [14]),
                       ("envelopes", list(range(13, 3, -1))), ("envelopes", [3]),
                       ("body", 3), ("body", 4)]
    f = Fixture([1, 2, 3], deleted={3})
    assert result(f.reader, "m1", limit=10) == (["m2"], "m2")
    f = Fixture([1, 2, 3])
    assert result(f.reader, " <m3>", limit=10) == ([], "m3")
    assert f.calls == [("snapshot",), ("envelopes", [3])]
    f = Fixture([1, 2, 3], ids={3: " <folded@example.invalid>", 2: "", 1: "< >"})
    messages, cursor = f.reader.poll(None, limit=10)
    assert [m.message_id for m in messages] == ["2", "folded@example.invalid"]
    assert cursor == "folded@example.invalid"
    assert (messages[-1].fetch_id, messages[-1].sender, messages[-1].body,
            messages[-1].subject, messages[-1].mailbox_address, messages[-1].reply_to) == (
                "3", "sender@example.invalid", "body-3", "Subject",
                "fixture@example.invalid", "parent@example.invalid")
    # Known IDs are not an anchor for initial bootstrap.
    f = Fixture([1, 2])
    assert result(f.reader, None, known_message_ids={"m2"}) == (["m1", "m2"], "m2")
    for bad, reason in [("sequence", "stable IMAP UIDs"), ("unexpected", "unexpected IMAP UID"),
                        ("duplicate", "unexpected IMAP UID")]:
        refuses(Fixture([1], bad=bad), "m1", reason)
    refuses(Fixture([1, 2]), "absent", "outside bounded snapshot")
    f = Fixture([1])
    old_clock = gmail.time.monotonic
    ticks = iter([0.0, 45.0])
    gmail.time.monotonic = lambda: next(ticks)
    try:
        refuses(f, "m1", "exceeded its time budget")
    finally:
        gmail.time.monotonic = old_clock
    assert f.calls == [("snapshot",)]
    f = Fixture([1, 2, 3], bad="body")
    try:
        f.reader.poll("m1")
    except RuntimeError as err:
        assert str(err) == "fixture body failure"
    else:
        raise AssertionError("expected body failure")
    assert f.calls == [("snapshot",), ("envelopes", [3]), ("envelopes", [2, 1]),
                       ("body", 2), ("body", 3)]
    print("legacy decoded Gmail polling: 17 fixture cases passed; exact effect traces checked")


if __name__ == "__main__":
    main()
