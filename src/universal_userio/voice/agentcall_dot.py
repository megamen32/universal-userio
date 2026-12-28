"""The owner's own call goes to his ChatGPT dot first; the assistant takes it when the dot does not.

The dot lives in a browser on another server, behind a bridge (dot-phone) made for Asterisk.
It is asked over FastAGI to start the call and answers with a call id once the dot has picked
up; the sound then goes over AudioSocket. Closing the connection hangs up the dot.
"""
import asyncio
import audioop
import math
import os
import struct
import sys
import time
import uuid
from pathlib import Path

AUDIO, MATRIX_AUDIO, HANGUP, CALL_ID = 0x10, 0x16, 0x00, 0x01
ANSWER_SECONDS = 15
SHORT_CALL, CALL_AGAIN = 20, 60  # a call to the dot dropped this early and repeated this soon is for the assistant
ASSISTANT_KEYS = "0*"
_last_dot_call = (0.0, 0.0)  # when it ended, how long it lasted


STATE = "/var/lib/agentcall/phone-line/state/"


def dot_address() -> tuple[str, int, int] | None:
    """Host, request port and sound port of the dot; None when the owner's calls go straight to the assistant."""
    switch = Path(os.environ.get("AGENTCALL_DOT_SWITCH", STATE + "incoming-dot"))
    try:
        return bridge_address() if switch.read_text().strip() == "on" else None
    except OSError:
        return None


def bridge_address() -> tuple[str, int, int] | None:
    try:
        host, request, sound = os.environ["AGENTCALL_DOT_BRIDGE"].split(":")
        return host, int(request), int(sound)
    except (KeyError, ValueError):
        return None


def matrix_dot_address(caller: str, callee: str) -> tuple[str, int, int] | None:
    """The same for a Matrix call. The switch is a file with lines "<who calls> <whom>": nobody else gets the dot."""
    switch = Path(os.environ.get("AGENTCALL_MATRIX_DOT_SWITCH", STATE + "incoming-dot-matrix"))
    try:
        pairs = [line.split() for line in switch.read_text().splitlines()]
    except OSError:
        return None
    return bridge_address() if [caller, callee] in pairs else None


def wants_assistant(now: float | None = None) -> bool:
    """He hung up on the dot at once and dialed again."""
    ended, lasted = _last_dot_call
    return bool(ended) and lasted < SHORT_CALL and (time.monotonic() if now is None else now) - ended < CALL_AGAIN


def ringing(index: int) -> bytes:
    """20 ms of the usual ringing tone: 425 Hz, one second of every four."""
    if index % 200 >= 50:
        return bytes(320)
    return struct.pack("<160h", *(int(5000 * math.sin(2 * math.pi * 425 * (index * 160 + i) / 8000)) for i in range(160)))


def frame(kind: int, body: bytes = b"") -> bytes:
    return bytes((kind,)) + struct.pack("!H", len(body)) + body


async def _read(reader) -> tuple[int, bytes]:
    head = await reader.readexactly(3)
    return head[0], await reader.readexactly(struct.unpack("!H", head[1:])[0])


async def ask_for_dot(host: str, port: int) -> bytes:
    """The id of a call that the dot has picked up. The bridge just closes when there is no dot."""
    reader, writer = await asyncio.open_connection(host, port)
    try:
        writer.write(b"agi_network: yes\nagi_request: agi://bridge/dot\n\n")
        words = (await reader.readuntil(b"\n")).split()
        if words[:3] != [b"SET", b"VARIABLE", b"DOT_CALL"] or len(words) != 4:
            raise ConnectionError("the bridge did not name a call")
        writer.write(b"200 result=1\n")
        await writer.drain()
        return uuid.UUID(words[3].decode()).bytes
    except ValueError as error:
        raise ConnectionError("the bridge did not name a call") from error
    finally:
        writer.close()


class _CallerPCM:
    """Adapt the exact 48 kHz Matrix media format to Dot's 8 kHz mono wire."""
    def __init__(self, sample_rate):
        if sample_rate not in (8000, 48000):
            raise ValueError("unsupported Dot caller PCM rate")
        self.rate = sample_rate
        self.kind = MATRIX_AUDIO if sample_rate == 48000 else AUDIO
        self.down = self.up = None

    def to_dot(self, kind, body):
        if kind != self.kind:
            return None
        if self.rate == 8000:
            return body
        if len(body) != 1920:
            return None
        converted, self.down = audioop.ratecv(body, 2, 1, self.rate, 8000, self.down)
        return converted

    def to_caller(self, body):
        if self.rate == 8000:
            return frame(AUDIO, body)
        if len(body) != 320:
            return None
        if self.up is None:
            # Seed one preceding sample so a 20 ms 8 kHz frame yields exactly
            # 20 ms at 48 kHz, including the first frame; keep state thereafter.
            _, self.up = audioop.ratecv(body[:2], 2, 1, 8000, self.rate, None)
        converted, self.up = audioop.ratecv(body, 2, 1, 8000, self.rate, self.up)
        return frame(self.kind, converted)


async def talk_to_dot(reader, writer, address, *, phone=None, answer_seconds: float = ANSWER_SECONDS) -> str:
    """Join the caller with the dot. Returns 'hung_up', or why the assistant takes over:
    'no_answer', 'key' or 'dot_left'. `phone` reports keys that never become a sound (PhoneKeys)."""
    global _last_dot_call
    try:
        pcm = _CallerPCM(getattr(writer, 'sample_rate', 8000))
    except ValueError:
        return 'no_answer'
    from agentcall_voice_access import ToneDetector
    host, request_port, sound_port = address
    keys = ToneDetector(blocks=4)  # longer than any vowel keeps two pure tones
    started, answered = time.monotonic(), asyncio.Event()
    dot_writer, tasks, stopping = None, [], False
    sent = started  # the bridge takes thirty seconds without a frame for a dead line
    picked_up, spoken = None, 0  # for the log: seconds until the answer, frames with sound in them

    async def connect():
        nonlocal dot_writer, picked_up, spoken
        call_id = await ask_for_dot(host, request_port)
        dot_reader, dot_writer = await asyncio.open_connection(host, sound_port)
        dot_writer.write(frame(CALL_ID, call_id))
        while True:
            kind, body = await _read(dot_reader)
            if kind == HANGUP:
                return
            if kind == AUDIO:
                payload = pcm.to_caller(body)
                if payload is None:
                    continue
                if not answered.is_set():
                    picked_up = time.monotonic() - started
                    answered.set()
                spoken += audioop.rms(body, 2) > 200
                writer.write(payload)
                await writer.drain()

    async def dot_side():
        try:
            await connect()
        except (OSError, asyncio.IncompleteReadError):
            pass
        return "dot_left" if answered.is_set() else "no_answer"

    async def caller_side():
        nonlocal sent
        try:
            while True:
                kind, body = await _read(reader)
                if kind == HANGUP:
                    return "hung_up"
                if stopping:
                    return ""  # after a whole frame: the assistant reads on from the next one
                body = pcm.to_dot(kind, body)
                if not body:
                    continue
                if any(key in ASSISTANT_KEYS for key in keys.feed(body)):
                    return "key"
                if dot_writer is not None and not dot_writer.is_closing():
                    try:
                        sent = time.monotonic()
                        dot_writer.write(frame(AUDIO, body))
                        await dot_writer.drain()
                    except OSError:
                        pass  # the other task says what happened to the dot
        except (OSError, asyncio.IncompleteReadError):
            return "hung_up"

    pressed = asyncio.Event()
    if phone is not None:
        phone.on_key = lambda key: pressed.set() if key in ASSISTANT_KEYS else None

    async def key_side():
        await pressed.wait()
        return "key"

    async def ring():
        index = 0
        while not answered.is_set():
            if index * 0.02 >= answer_seconds:
                return "no_answer"
            try:
                writer.write(pcm.to_caller(ringing(index)))
                await writer.drain()
            except OSError:
                return "hung_up"
            index += 1
            await asyncio.sleep(max(0, started + index * 0.02 - time.monotonic()))
        while True:
            await asyncio.sleep(1)
            if time.monotonic() - sent > 1 and not dot_writer.is_closing():
                dot_writer.write(frame(AUDIO, bytes(320)))

    try:
        tasks = [asyncio.create_task(side()) for side in (caller_side, dot_side, key_side, ring)]
        done, _ = await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
        return next(task for task in tasks if task in done).result()
    finally:
        stopping = True
        if tasks:
            await asyncio.wait(tasks[:1], timeout=1)
        for task in tasks:
            task.cancel()
        await asyncio.gather(*tasks, return_exceptions=True)
        if dot_writer is not None:
            dot_writer.close()
        _last_dot_call = (time.monotonic(), time.monotonic() - started)
        print(f"[agentcall] dot picked_up={'no' if picked_up is None else f'{picked_up:.1f}s'} spoke={spoken / 50:.1f}s "
              f"lasted={_last_dot_call[1]:.1f}s", file=sys.stderr, flush=True)
