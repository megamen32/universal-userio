"""Execute the existing Python EmailChannel against fictional rows only.

Companion oracle for email_read_adapter_parity.rs. Run directly; the
injected port never constructs an IMAP or SMTP transport.
"""
import asyncio
import importlib.util
import sys
from pathlib import Path
from datetime import datetime, timezone

ROOT = Path(__file__).resolve().parents[4]
sys.path.insert(0, str(ROOT / "src"))
spec = importlib.util.spec_from_file_location(
    "fixture_email_module", ROOT / "src/universal_userio/channels/email.py"
)
mail = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = mail
spec.loader.exec_module(mail)
DATE = datetime(2026, 1, 1, 12, 30, tzinfo=timezone.utc)


def row(uid, sender, body="", message_id="", reply=None, media=None, date=None):
    return dict(uid=uid, sender=sender, body=body, message_id=message_id,
                in_reply_to=reply, attachments=media or [], date=date)


ROWS = [
    row(7, "first@example.invalid", "first body", " \t<fixture@example.invalid> \r",
        "<parent@example.invalid>", [("one.txt", "text/plain", b"x"),
                                     ("ignored.pdf", "application/pdf", b"y")], DATE),
    row(8, "second@example.invalid", "second body", "bad"),
    row(9, "first@example.invalid", "another body", "<two@example.invalid>"),
    row(10, "", "empty sender", ""),
    row(11, "first@example.invalid", "", "<one> <two>"),
]


class Fake:
    def __init__(self):
        self.calls = []

    def fetch(self, *, limit=20):
        self.calls.append(("page", limit))
        return ROWS[:limit]

    def fetch_raw(self, *, uid):
        self.calls.append(("one", uid))
        return next((r for r in ROWS if r["uid"] == uid), None)


async def main():
    fake = Fake()
    channel = mail.EmailChannel(fake, projection_evaluator=None)
    chats = await channel.list_chats()
    assert [r.id for r in chats] == ["first@example.invalid", "second@example.invalid"]
    assert all(r.id == r.title and r.kind == "dm" and r.unread_count == 0
               and r.username is None for r in chats)
    for limit, expected in [(1, [7]), (0, [7, 9, 11]), (-1, [7, 9]),
                            (-(2**63), []), (101, [7, 9, 11])]:
        assert [r.id for r in await channel.read_chat("first@example.invalid", limit)] == expected
    assert await channel.read_chat("FIRST@example.invalid") == []
    m = await channel.read_message("first@example.invalid", 7)
    assert (m.id, m.chat_id, m.sender_id, m.text, m.date, m.provider_message_id,
            m.provider_reply_to_message_id, m.media_type, m.filename, m.out,
            m.reply_to_msg_id, m.caption, m.buttons) == (
        7, "first@example.invalid", "first@example.invalid", "first body", DATE,
        "<fixture@example.invalid>", "<parent@example.invalid>", "text/plain",
        "one.txt", False, None, None, (),
    )
    assert await channel.read_message("second@example.invalid", 7) is None
    assert await channel.read_message("first@example.invalid", 99) is None
    assert (await channel.read_message("first@example.invalid", 11)).provider_message_id is None
    assert fake.calls == [
        ("page", 100), ("page", 100), ("page", 100), ("page", 100),
        ("page", 100), ("page", 101), ("page", 100), ("one", 7),
        ("one", 7), ("one", 99), ("one", 11),
    ]
    print("legacy EmailChannel read contract: 10 cases passed; 11 exact effect calls")


if __name__ == "__main__":
    asyncio.run(main())
