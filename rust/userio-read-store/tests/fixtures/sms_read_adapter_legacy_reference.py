"""Run the legacy SMS read adapter and SDK against fictional snapshots.
No Android gateway, recipient numbers, credentials, or network calls.
"""
import asyncio
import importlib.util
import sys
from pathlib import Path
from types import SimpleNamespace
from datetime import datetime, timezone

ROOT = Path(__file__).resolve().parents[4]
sys.path.insert(0, str(ROOT / "src"))
spec = importlib.util.spec_from_file_location(
    "fixture_sms_module", ROOT / "src/universal_userio/channels/sms.py"
)
sms = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = sms
spec.loader.exec_module(sms)
from userio_adapter_sdk import stable_ref_id


def row(sender, message_id, body, received_at=0.0):
    return SimpleNamespace(sender=sender, message_id=message_id, body=body, received_at=received_at)


ROWS = [
    row("++fiction-a", "gw-fixture-one", "one", 1725312000.125),
    row("+fiction-b", "gw-fixture-two", "two"),
    row("fiction-a", "gw-fixture-three", "three", -0.5),
    row("+", "gw-fixture-empty", "ignored listing"),
    row("+fiction-a", "gw-fixture-one", "duplicate ID", 3.0),
    row(" fiction-a", "gw-fixture-space", "space is preserved"),
]


class Fake:
    def __init__(self, rows=ROWS):
        self.rows = rows
        self.calls = 0

    def inbound(self):
        self.calls += 1
        return self.rows


async def main():
    fake = Fake()
    channel = sms.AndroidSmsChannel(fake)
    chats = await channel.list_chats()
    assert [r.id for r in chats] == ["fiction-a", "fiction-b", " fiction-a"]
    assert all(r.id == r.title and r.kind == "dm" and r.unread_count == 0
               and r.username is None for r in chats)
    for limit, expected in [(1, ["one"]), (0, ["one", "three", "duplicate ID"]),
                            (-1, ["one", "three"]), (-(2**63), [])]:
        assert [m.text for m in await channel.read_chat("++fiction-a", limit)] == expected
    assert await channel.read_chat("FICTION-A") == []
    assert [m.text for m in await channel.read_chat(" fiction-a")] == ["space is preserved"]
    m = await channel.read_message("fiction-a", stable_ref_id("gw-fixture-one"))
    assert (m.id, m.chat_id, m.sender_id, m.text, m.date, m.out, m.provider_message_id,
            m.provider_reply_to_message_id, m.media_type, m.filename, m.caption,
            m.reply_to_msg_id, m.buttons) == (
        stable_ref_id("gw-fixture-one"), "fiction-a", "fiction-a", "one",
        datetime.fromtimestamp(1725312000.125, tz=timezone.utc), False,
        None, None, None, None, None, None, (),
    )
    assert await channel.read_message("fiction-b", stable_ref_id("gw-fixture-one")) is None
    assert await channel.read_message("fiction-a", stable_ref_id("absent")) is None
    two = await channel.read_message("fiction-b", stable_ref_id("gw-fixture-two"))
    assert two.date is None
    three = await channel.read_message("fiction-a", stable_ref_id("gw-fixture-three"))
    assert three.date == datetime.fromtimestamp(-0.5, tz=timezone.utc)
    assert fake.calls == 12
    for value, expected in [
        (0.0000005, "1970-01-01T00:00:00+00:00"),
        (0.0000015, "1970-01-01T00:00:00.000002+00:00"),
        (-0.0000005, "1970-01-01T00:00:00+00:00"),
        (-0.0000015, "1969-12-31T23:59:59.999998+00:00"),
        (1.9999996, "1970-01-01T00:00:02+00:00"),
    ]:
        singleton = sms.AndroidSmsChannel(Fake([row("fiction-a", "fixture", "x", value)]))
        result = await singleton.read_chat("fiction-a")
        assert result[0].date.isoformat() == expected
    assert [stable_ref_id(v) for v in ["gw-fixture-one", "gw-fixture-two",
                                       "gw-fixture-three", "absent", ""]] == [
        213470193207054, 133116812847489, 53097757192991, 99864482723125, 250348346448124]
    print("legacy SMS read contract passed; 12 exact inbound effect calls")


if __name__ == "__main__":
    asyncio.run(main())
