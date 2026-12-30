import asyncio
import math
import struct
import uuid

import pytest

from universal_userio.voice import agentcall_dot as dot
from universal_userio.voice import agentcall_voice_access as access

CALL = uuid.UUID("11111111-2222-3333-4444-555555555555")
SPEECH = struct.pack("<160h", *(int(6000 * math.sin(2 * math.pi * 300 * i / 8000)) for i in range(160)))


@pytest.fixture(autouse=True)
def modules(monkeypatch):
    monkeypatch.setitem(__import__("sys").modules, "agentcall_voice_access", access)
    monkeypatch.setattr(dot, "_last_dot_call", (0.0, 0.0))


def tone(low, high, frames):
    samples = [int(6000 * (math.sin(2 * math.pi * low * i / 8000) + math.sin(2 * math.pi * high * i / 8000)))
               for i in range(160 * frames)]
    raw = struct.pack(f"<{len(samples)}h", *samples)
    return [raw[i:i + 320] for i in range(0, len(raw), 320)]


class Caller:
    """What Asterisk is for the voice service."""

    def __init__(self, sample_rate=8000):
        self.reader, self.heard = asyncio.StreamReader(), []
        self.sample_rate = sample_rate
        self.kinds = []

    def says(self, body):
        self.reader.feed_data(dot.frame(0x16 if self.sample_rate == 48000 else dot.AUDIO, body))

    def write(self, data):
        self.heard.append(data[3:])
        self.kinds.append(data[0])

    async def drain(self):
        await asyncio.sleep(0)


def call(bridge, act, *, sample_rate=8000, **options):
    """Run one call against a bridge that behaves like dot-phone."""
    async def run():
        closed = asyncio.Event()

        async def serve(reader, writer):
            kind, body = await dot._read(reader)
            assert (kind, body) == (dot.CALL_ID, CALL.bytes)
            try:
                await bridge(reader, writer)
            except (OSError, asyncio.IncompleteReadError):
                pass
            finally:
                closed.set()
                writer.close()

        async def requested(reader, writer):
            await reader.readuntil(b"\n\n")
            writer.write(f"SET VARIABLE DOT_CALL {CALL}\n".encode())
            assert (await reader.readline()).startswith(b"200 result=1")

        servers = [await asyncio.start_server(side, "127.0.0.1", 0) for side in (requested, serve)]
        ports = [server.sockets[0].getsockname()[1] for server in servers]
        caller = Caller(sample_rate)
        acting = asyncio.create_task(act(caller))
        outcome = await asyncio.wait_for(
            dot.talk_to_dot(caller.reader, caller, dot.Dot("First", "Firstly", "127.0.0.1", *ports), **options), 5)
        acting.cancel()
        await asyncio.wait_for(closed.wait(), 2)  # the dot is always told that the call is over
        for server in servers:
            server.close()
        return outcome, caller
    return asyncio.run(run())


async def echo(reader, writer):
    while True:
        kind, body = await dot._read(reader)
        writer.write(dot.frame(kind, body))


async def talks(caller, *, frames=1000):
    for _ in range(frames):
        caller.says(SPEECH)
        await asyncio.sleep(0.005)


def test_sound_goes_both_ways_until_he_hangs_up():
    async def act(caller):
        await talks(caller, frames=20)
        caller.reader.feed_data(dot.frame(dot.HANGUP))
    outcome, caller = call(echo, act)
    assert outcome == "hung_up" and SPEECH in caller.heard


def test_he_hears_ringing_and_then_the_assistant_when_the_dot_is_silent():
    async def silent(reader, writer):
        await reader.read()
    outcome, caller = call(silent, talks, answer_seconds=0.2)
    assert outcome == "no_answer" and caller.heard[0] == dot.ringing(0) and any(caller.heard[0])


def test_the_assistant_takes_over_when_the_dot_leaves():
    async def leaves(reader, writer):
        writer.write(dot.frame(dot.AUDIO, SPEECH))
        await writer.drain()
    assert call(leaves, talks)[0] == "dot_left"


@pytest.mark.parametrize("there", [False, True])
def test_no_bridge_or_no_dot_is_the_assistant_at_once(there):
    async def run():
        caller, port = Caller(), 1

        async def absent(reader, writer):
            await reader.readuntil(b"\n\n")
            writer.close()
        if there:
            server = await asyncio.start_server(absent, "127.0.0.1", 0)
            port = server.sockets[0].getsockname()[1]
        return await asyncio.wait_for(dot.talk_to_dot(caller.reader, caller, dot.Dot("First", "Firstly", "127.0.0.1", port, 1)), 3)
    assert asyncio.run(run()) == "no_answer"
    assert not dot.wants_assistant()  # a busy dot is asked again when he calls again


@pytest.mark.parametrize("low, high", [(941, 1336), (941, 1209)])
def test_zero_or_star_calls_the_assistant_and_the_stream_stays_whole(low, high):
    async def act(caller):
        await talks(caller, frames=5)
        for body in tone(low, high, 6):
            caller.says(body)
        await talks(caller)

    outcome, caller = call(echo, act)
    assert outcome == "key"
    rest = bytes(caller.reader._buffer)
    assert not rest or rest[0] == dot.AUDIO and rest[1:3] == b"\x01\x40"


def test_another_key_stays_with_the_dot():
    async def act(caller):
        for body in tone(697, 1209, 8):
            caller.says(body)
        await talks(caller, frames=5)
        caller.reader.feed_data(dot.frame(dot.HANGUP))
    assert call(echo, act)[0] == "hung_up"


def test_a_call_dropped_at_once_and_repeated_is_for_the_assistant(monkeypatch):
    assert not dot.wants_assistant(100)
    monkeypatch.setattr(dot, "_last_dot_call", (100.0, 5.0))
    assert dot.wants_assistant(130) and not dot.wants_assistant(200)
    monkeypatch.setattr(dot, "_last_dot_call", (100.0, 300.0))
    assert not dot.wants_assistant(130)


TWO = "First Firstly 192.0.2.1:9092:9096; Second Second 192.0.2.2:9192:9196"


def test_the_switch_names_the_dot_and_is_read_for_every_call(tmp_path, monkeypatch):
    switch = tmp_path / "incoming-dot"
    monkeypatch.setenv("AGENTCALL_DOT_SWITCH", str(switch))
    monkeypatch.setenv("AGENTCALL_DOTS", TWO)
    assert dot.phone_dot() is None
    switch.write_text("on\n")
    assert dot.phone_dot() == ("First", "Firstly", "192.0.2.1", 9092, 9096)
    switch.write_text("Second\n")
    assert dot.phone_dot().host == "192.0.2.2"
    switch.write_text("off\n")
    assert dot.phone_dot() is None


def test_a_broken_entry_does_not_hide_the_other_dots(monkeypatch):
    monkeypatch.setenv("AGENTCALL_DOTS", "Broken; " + TWO + ";")
    assert [one.name for one in dot.dots()] == ["First", "Second"]
    assert "Firstly" in dot.dots()[0].words["asked"]


def test_he_hears_the_words_first_and_then_the_ringing():
    async def silent(reader, writer):
        await reader.read()
    outcome, caller = call(silent, talks, answer_seconds=0.2, words=SPEECH * 3)
    assert outcome == "no_answer" and caller.heard[:4] == [SPEECH] * 3 + [dot.ringing(0)]


def test_matrix_audio_uses_48k_frames_in_both_directions():
    incoming = struct.pack("<960h", *(int(6000 * math.sin(2 * math.pi * 300 * i / 48000)) for i in range(960)))
    received = []
    async def bridge(reader, writer):
        while True:
            kind, body = await dot._read(reader)
            assert kind == dot.AUDIO and len(body) == 320
            received.append(body)
            writer.write(dot.frame(dot.AUDIO, SPEECH))
            await writer.drain()
    async def act(caller):
        for _ in range(12):
            caller.says(incoming)
            await asyncio.sleep(0.01)
        caller.reader.feed_data(dot.frame(dot.HANGUP))
    outcome, caller = call(bridge, act, sample_rate=48000)
    assert outcome == "hung_up" and received and any(received[0])
    assert caller.kinds and set(caller.kinds) == {0x16}
    assert all(len(frame) == 1920 for frame in caller.heard)
    assert any(any(frame) for frame in caller.heard)


def test_matrix_no_answer_keeps_fallback_and_valid_ringing():
    async def silent(reader, writer):
        await reader.read()
    async def act(caller):
        while True:
            caller.says(bytes(1920))
            await asyncio.sleep(0.01)
    outcome, caller = call(silent, act, sample_rate=48000, answer_seconds=0.08)
    assert outcome == "no_answer"
    assert caller.kinds and set(caller.kinds) == {0x16}
    assert all(len(frame) == 1920 for frame in caller.heard)
    assert any(caller.heard[0])


def test_matrix_gets_the_dot_only_for_the_named_pair(tmp_path, monkeypatch):
    switch = tmp_path / "incoming-dot-matrix"
    monkeypatch.setenv("AGENTCALL_MATRIX_DOT_SWITCH", str(switch))
    monkeypatch.setenv("AGENTCALL_DOTS", TWO)
    owner, bot = "@owner:matrix.example", "@bot:matrix.example"
    assert dot.matrix_dot(owner, bot) is None
    switch.write_text(f"{owner} {bot} Second\n")
    assert dot.matrix_dot(owner, bot).name == "Second"
    assert dot.matrix_dot(bot, owner) is None
    assert dot.matrix_dot("@who:matrix.example", bot) is None
