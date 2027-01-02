"""The owner's own call goes to his ChatGPT dot first; the assistant takes it when the dot does not.

The dot lives in a browser on another server, behind a bridge (dot-phone) made for Asterisk.
It is asked over FastAGI to start the call and answers with a call id once the dot has picked
up; the sound then goes over AudioSocket. Closing the connection hangs up the dot.
"""
import asyncio
import math
import os
import re
import struct
import sys
import time
import uuid
from pathlib import Path
from typing import NamedTuple

try:
    from universal_userio.voice.agentcall_bridge.pcm import pcm16_levels, resample_pcm16
except ModuleNotFoundError as error:
    if error.name not in {"universal_userio", "universal_userio.voice"}:
        raise
    from agentcall_bridge.pcm import pcm16_levels, resample_pcm16

AUDIO, MATRIX_AUDIO, HANGUP, CALL_ID = 0x10, 0x16, 0x00, 0x01
ANSWER_SECONDS = 15
SHORT_CALL, CALL_AGAIN = 20, 60  # a call to the dot dropped this early and repeated this soon is for the assistant
ASSISTANT_KEYS = "0*"
_last_dot_call = (0.0, 0.0)  # when it ended, how long it lasted


STATE = "/var/lib/agentcall/phone-line/state/"


class Dot(NamedTuple):
    name: str
    whom: str  # the same name after "Переключаю на"
    host: str
    request_port: int
    sound_port: int

    @property
    def words(self) -> dict[str, str]:
        """What the caller hears from us about this dot; spoken beforehand by prepare_fixed_speech."""
        return {"asked": f"Переключаю на {self.whom}.",
                "no_answer": f"{self.name} не берёт трубку, отвечаю я.",
                "dot_left": f"{self.name} уже не на линии, дальше я."}


def dots() -> list[Dot]:
    """AGENTCALL_DOTS: "Гоша Гошу 192.0.2.1:9092:9096; Пэт Пэт 192.0.2.1:9192:9196". One more dot is one more entry."""
    found = []
    for entry in os.environ.get("AGENTCALL_DOTS", "").split(";"):
        try:
            name, whom, address = entry.split()
            host, request, sound = address.split(":")
            found.append(Dot(name, whom, host, int(request), int(sound)))
        except ValueError:
            if entry.strip():
                print("[agentcall] a dot in AGENTCALL_DOTS is not understood", file=sys.stderr, flush=True)
    return found


def _named(name: str) -> Dot | None:
    """`on` is the first dot of the list."""
    return next((dot for dot in dots() if name in (dot.name, "on")), None)


def phone_dot() -> Dot | None:
    """The dot for the owner's phone calls. The switch is a file with its name; without it the assistant answers."""
    try:
        return _named(Path(os.environ.get("AGENTCALL_DOT_SWITCH", STATE + "incoming-dot")).read_text().strip())
    except OSError:
        return None


PHONE_DOT_ERROR = "named_dot_route_unavailable"


def valid_phone_dot_caller(number: str) -> bool:
    """Canonical normalized ASCII digits, never the 8-prefixed national form."""
    return (isinstance(number, str) and bool(re.fullmatch(r"[1-9][0-9]{7,14}", number))
            and not (len(number) == 11 and number.startswith("8")))


def parse_phone_dot_map(text: str) -> dict[str, str]:
    """Parse the private map: unique canonical caller digits and exact Dot names."""
    routes: dict[str, str] = {}
    names: set[str] = set()
    for line in text.splitlines():
        if not line.strip():
            continue
        parts = line.split()
        if len(parts) != 2:
            raise ValueError(PHONE_DOT_ERROR)
        number, name = parts
        if (not valid_phone_dot_caller(number) or name == "on"
                or number in routes or name in names):
            raise ValueError(PHONE_DOT_ERROR)
        routes[number] = name
        names.add(name)
    return routes


def resolve_named_phone_dot(name: str, registered: list[Dot], primary: Dot | None) -> Dot:
    """Resolve an exact registered Dot that is safe as an alternate route."""
    matches = [item for item in registered if item.name == name]
    if len(matches) != 1:
        raise ValueError(PHONE_DOT_ERROR)
    selected = matches[0]
    if primary is not None and selected.name == primary.name:
        raise ValueError(PHONE_DOT_ERROR)
    ports = {selected.request_port, selected.sound_port}
    # Reusing either bridge endpoint can select the wrong running Dot.
    if (len(ports) != 2 or not all(0 < port <= 65535 for port in ports)
            or any(item is not selected and item.host == selected.host
                   and ports.intersection((item.request_port, item.sound_port))
                   for item in registered)):
        raise ValueError(PHONE_DOT_ERROR)
    return selected


def named_phone_dot(caller_digits: str) -> Dot | None:
    """Select an exact registered name from the private incoming caller map.

    Called only after the existing host incoming admission; this is routing,
    not caller authentication or an owner-mode grant. Unset means disabled.
    """
    filename = os.environ.get("AGENTCALL_PHONE_DOT_MAP")
    if not filename or not valid_phone_dot_caller(caller_digits):
        return None
    try:
        text = Path(filename).read_text(encoding="utf-8")
    except (OSError, UnicodeError):
        raise ValueError(PHONE_DOT_ERROR) from None
    name = parse_phone_dot_map(text).get(caller_digits)
    if name is None:
        return None
    return resolve_named_phone_dot(name, dots(), phone_dot())


def matrix_dot(caller: str, callee: str) -> Dot | None:
    """The same for a Matrix call: lines "<who calls> <whom> <name of the dot>". Nobody else gets a dot."""
    switch = Path(os.environ.get("AGENTCALL_MATRIX_DOT_SWITCH", STATE + "incoming-dot-matrix"))
    try:
        lines = [line.split() for line in switch.read_text().splitlines()]
    except OSError:
        return None
    return next((_named(line[2]) for line in lines if len(line) == 3 and line[:2] == [caller, callee]), None)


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
        converted, self.down = resample_pcm16(body, self.rate, 8000, self.down)
        return converted

    def to_caller(self, body):
        if self.rate == 8000:
            return frame(AUDIO, body)
        if len(body) != 320:
            return None
        if self.up is None:
            # Seed one preceding sample so a 20 ms 8 kHz frame yields exactly
            # 20 ms at 48 kHz, including the first frame; keep state thereafter.
            _, self.up = resample_pcm16(body[:2], 8000, self.rate, None)
        converted, self.up = resample_pcm16(body, 8000, self.rate, self.up)
        return frame(self.kind, converted)


async def talk_to_dot(reader, writer, dot: Dot, *, words: bytes = b"", phone=None, answer_seconds: float = ANSWER_SECONDS, remember_redial: bool = True) -> str:
    """Join the caller with the dot. Returns 'hung_up', or why the assistant takes over:
    'no_answer', 'key' or 'dot_left'. `words` (8 kHz speech) are heard before the ringing. `phone` reports keys that never become a sound (PhoneKeys)."""
    global _last_dot_call
    try:
        pcm = _CallerPCM(getattr(writer, 'sample_rate', 8000))
    except ValueError:
        return 'no_answer'
    from agentcall_voice_access import ToneDetector
    keys = ToneDetector(blocks=4)  # longer than any vowel keeps two pure tones
    started, answered = time.monotonic(), asyncio.Event()
    dot_writer, tasks, stopping, outcome = None, [], False, ''
    sent = started  # the bridge takes thirty seconds without a frame for a dead line
    picked_up, spoken = None, 0  # for the log: seconds until the answer, frames with sound in them

    async def connect():
        nonlocal dot_writer, picked_up, spoken
        call_id = await ask_for_dot(dot.host, dot.request_port)
        dot_reader, dot_writer = await asyncio.open_connection(dot.host, dot.sound_port)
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
                spoken += pcm16_levels(body)[0] > 200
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
        index, said = 0, len(words) // 320
        while not answered.is_set():
            if index * 0.02 >= answer_seconds:
                return "no_answer"
            try:
                writer.write(pcm.to_caller(words[index * 320:(index + 1) * 320] if index < said else ringing(index - said)))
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
        outcome = next(task for task in tasks if task in done).result()
        return outcome
    finally:
        stopping = True
        if tasks:
            await asyncio.wait(tasks[:1], timeout=1)
        for task in tasks:
            task.cancel()
        await asyncio.gather(*tasks, return_exceptions=True)
        if dot_writer is not None:
            dot_writer.close()
        lasted = time.monotonic() - started
        if outcome == "hung_up" and remember_redial:
            _last_dot_call = (time.monotonic(), lasted)
        print(f"[agentcall] dot picked_up={'no' if picked_up is None else f'{picked_up:.1f}s'} spoke={spoken / 50:.1f}s "
              f"lasted={lasted:.1f}s", file=sys.stderr, flush=True)
