"""Pure call-quality decisions: what counts as speech, when a quiet line ends, how a warm-up failed.

No I/O here. The bridge measures audio and acts; these functions only decide.
Evidence: the owner's test call of 2026-12-29, where recognizer phrases heard on
near silence became turns and the line stayed up for minutes.
"""
from __future__ import annotations

import json
import math
import re
from array import array
from typing import NamedTuple

# Frame RMS (16-bit PCM). In that call the person speaking into the phone was
# 700-2500 per second with frames to 4600; far talk and hiss were 1-240 with
# frames below about 1000.
LOUD_LEVEL = 800      # at or above: said into the phone, whatever the words
QUIET_LEVEL = 300     # below: near silence for short polite words
VOICED_LEVEL = 80     # a frame this loud carries some sound (the soft VAD threshold)
MIN_VOICED_SECONDS = 0.2
LEVEL_PERCENTILE = 0.9

# Phrases a speech recognizer writes for empty or noisy audio (film credits).
_CREDITS = re.compile(
    r"^(?:продолжение следует"
    r"|(?:редактор |корректор )?субтитр\w*(?: \w+)? (?:сделал|создавал|делал|подготовил|выполнил|редактировал)\w*(?: .*)?"
    r"|спасибо за просмотр\w*"
    r"|подписывайтесь на (?:наш )?канал\w*"
    r"|(?:dimatorzok|диматорзок))$"
)
_POLITE = re.compile(r"^(?:спасибо(?: большое| вам)?|благодарю)$")


class AudioMeasure(NamedTuple):
    level: float           # the LEVEL_PERCENTILE frame RMS
    voiced_seconds: float  # frames at or above VOICED_LEVEL
    seconds: float


def audio_measure(pcm: bytes, rate: int = 8000, frame_seconds: float = 0.02) -> AudioMeasure:
    samples = array("h")
    samples.frombytes(pcm[: len(pcm) // 2 * 2])
    step = max(1, int(rate * frame_seconds))
    levels = sorted(
        math.sqrt(sum(x * x for x in samples[i:i + step]) / len(samples[i:i + step]))
        for i in range(0, len(samples), step)
    )
    if not levels:
        return AudioMeasure(0.0, 0.0, 0.0)
    level = levels[min(len(levels) - 1, int(len(levels) * LEVEL_PERCENTILE))]
    voiced = sum(1 for value in levels if value >= VOICED_LEVEL) * frame_seconds
    return AudioMeasure(level, voiced, len(samples) / rate)


def _plain(text: str) -> str:
    words = re.sub(r"[^\w\s]", " ", str(text).casefold().replace("ё", "е"))
    return " ".join(words.split())


def is_speech_for_us(text: str, measure: AudioMeasure | None) -> bool:
    """False only for a known empty-audio phrase heard on quiet audio; when in doubt keep the words."""
    plain = _plain(text)
    if measure is None:
        return True
    if _CREDITS.match(plain):
        return measure.level >= LOUD_LEVEL
    if _POLITE.match(plain):
        return measure.level >= QUIET_LEVEL and measure.voiced_seconds >= MIN_VOICED_SECONDS
    return True


# A quiet outgoing line: ask once, then say goodbye and hang up.
QUIET_ASK_AFTER_SECONDS = 20.0
QUIET_GOODBYE_AFTER_SECONDS = 15.0
QUIET_ASK_WORDS = "Вы ещё здесь?"
QUIET_GOODBYE_WORDS = "Не слышу вас. До свидания, завершаю звонок."


def quiet_line_step(*, outgoing: bool, quiet_seconds: float, asked: bool, busy: bool) -> tuple[str, float]:
    """Return (action, seconds to wait before asking again).

    action: "wait", "ask", "hang_up", or "legacy" (incoming calls keep their own reprompt).
    busy means a command is running or the person is typing a code: never interrupt that.
    """
    if not outgoing:
        return "legacy", 0.0
    if busy:
        return "wait", QUIET_ASK_AFTER_SECONDS
    limit = QUIET_ASK_AFTER_SECONDS + (QUIET_GOODBYE_AFTER_SECONDS if asked else 0.0)
    if quiet_seconds < limit:
        return "wait", limit - quiet_seconds
    return ("hang_up" if asked else "ask"), 0.0


def warm_failure_detail(error: BaseException, body: bytes = b"") -> str:
    """One log line: the HTTP status and the server's own reason, bounded, no request data."""
    code = getattr(error, "code", None)
    if code is None:
        return f"{type(error).__name__}: {str(error)[:160]}"
    if not body:
        try:
            body = error.read(2048)
        except Exception:
            body = b""
    reason = body.decode("utf-8", "replace")
    try:
        parsed = json.loads(reason)
        if isinstance(parsed, dict):
            reason = str(parsed.get("detail") or parsed.get("error") or reason)
    except ValueError:
        pass
    reason = " ".join(reason.split())[:240]
    return f"HTTP {code}: {reason or getattr(error, 'reason', '')}"
