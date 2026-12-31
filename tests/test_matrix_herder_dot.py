"""Matrix callee and shared voice playback contract for a Herder reply chain."""
import asyncio
import sys
import types

import pytest

from universal_userio.voice import matrix_call_answer_worker as callee

CONTACT = "@dot:matrix.example"
OWNER = "@owner:matrix.example"
STRANGER = "@stranger:matrix.example"
PERSON = "11111111-2222-3333-4444-555555555555"


def test_matrix_dot_never_touches_media_for_another_registered_caller(monkeypatch):
    monkeypatch.setitem(sys.modules, "livekit", types.SimpleNamespace(rtc=object()))
    monkeypatch.setattr(callee, "server_voice_config", lambda c: c)
    monkeypatch.setenv("USERIO_MATRIX_DOT_CALLEE", CONTACT)
    monkeypatch.setenv("USERIO_MATRIX_DOT_ACCOUNT_REF", "matrix:test-dot")
    monkeypatch.setenv("USERIO_MATRIX_DOT_CALLER", OWNER)
    request = {
        "call": {"room_id": "!pair:matrix.example", "caller": STRANGER},
        "account": {"id": "matrix:test-dot", "matrix_user_id": CONTACT,
                    "homeserver": "https://matrix.example", "access_token": "fixture"},
        "rtc_auth_url": "https://rtc.example",
    }

    def unexpected(*args):
        pytest.fail("a stranger to the Dot must not reach Matrix HTTP or media")

    monkeypatch.setattr(callee, "_request", unexpected)
    with pytest.raises(PermissionError):
        asyncio.run(callee.answer_incoming_call(
            request, object(), broker=None, writer=None,
            identities={"matrix:" + STRANGER: PERSON},
        ))


def test_two_voice_turns_share_one_child_and_barge_in_does_not_replay(capsys):
    from time import monotonic
    from universal_userio.voice.agentcall_bridge.pcm import SpeechPCM
    from universal_userio.voice.agentcall_bridge.voice_turn import stream_voice_turn

    async def exercise():
        herder = ScriptedHerder()
        brain = herder.brain()
        hung_up, stopped = asyncio.Event(), asyncio.Event()

        class Audio:
            sample_rate = 8000
            paces_audio = True

            def __init__(self):
                self.frames = 0

            def write(self, data):
                self.frames += 1
                # Four frames for the holding word, then interrupt the first answer.
                if self.frames == 5:
                    stopped.set()

            async def drain(self):
                pass

        class Broker:
            def __init__(self):
                self.events = []

            async def emit(self, event):
                self.events.append(event)

        class Speech:
            config = types.SimpleNamespace(speech_speed=1)

            async def _synthesize_with_fallback(self, line):
                return SpeechPCM(b"\x01\x02" * 640, sample_rate=8000, applied_speed=1)

        audio, broker = Audio(), Broker()
        then = monotonic()
        result = await stream_voice_turn(
            audio, broker, "test-call", "Первый вопрос", brain, Speech(), hung_up, stopped,
            peer_fields={}, caller_timing={"ended_at": then, "oldest_at": then, "stt_seconds": 0.1},
        )
        assert result == "Первый ответ."
        assert stopped.is_set() and audio.frames == 5
        stopped.clear()
        then = monotonic()
        result = await stream_voice_turn(
            audio, broker, "test-call", "Второй вопрос", brain, Speech(), hung_up, stopped,
            peer_fields={}, caller_timing={"ended_at": then, "oldest_at": then, "stt_seconds": 0.1},
        )
        assert result == "Второй ответ."
        assert audio.frames == 13
        assert [row["text"] for row in broker.events] == [
            "Думаю.", "Первый ответ.", "Думаю.", "Второй ответ.",
        ]
        assert [name for name, _ in herder.calls].count("session_create") == 2  # same-key readback
        assert herder.calls[0][1] == herder.calls[1][1]
        assert herder.calls[0][1]["parent"] == "session:parent"
        assert herder.calls[0][1]["on_complete"] == "none"
        delivered = [a for n, a in herder.calls if n == "deliver_message"]
        assert len(delivered) == 1 and delivered[0]["session_ref"] == brain.child == "session:call-child"
        assert herder.history[-1]["text"].endswith("Длинные подробности, только в цепочке.")
        assert "голосовой звонок" in herder.history[2]["text"]
        assert herder.open_connections == 0 and brain.cleanup_acknowledged

    asyncio.run(asyncio.wait_for(exercise(), 5))
    log = capsys.readouterr().err
    assert log.count("utterance_end_to_progress_pcm_ms=") == 2
    assert log.count("utterance_end_to_pcm_ms=") == 2


def test_hangup_stops_only_the_pending_child_and_finishes_all_call_tasks():
    async def exercise():
        herder = ScriptedHerder(pending=True)
        brain = herder.brain()
        hung_up = asyncio.Event()
        spoken = []

        async def emit(phrase):
            spoken.append(phrase)

        before = asyncio.all_tasks()
        task = asyncio.create_task(brain.reply_stream_async("Вопрос", emit, hung_up))
        await asyncio.wait_for(herder.read_history.wait(), 1)
        hung_up.set()
        assert await asyncio.wait_for(task, 1) == ""
        assert spoken == ["Думаю."]
        stops = [payload for tool, payload in herder.calls if tool == "session_stop"]
        assert stops == [{"session_ref": "session:call-child", "request_key": "matrix-voice-test-call-1-stop"}]
        assert herder.open_connections == 0 and brain.cleanup_acknowledged
        assert asyncio.all_tasks() == before

    asyncio.run(exercise())


def test_capture_passes_last_voiced_frame_time_to_the_shared_turn(monkeypatch):
    from universal_userio.voice.agentcall_bridge import audio_buffer

    # This tests the capture boundary with the native PCM levels stand-in,
    # not the arithmetic in the separately packaged Rust extension.
    monkeypatch.setattr(audio_buffer, "pcm16_levels",
                        lambda frame: (800, 900, False) if any(frame) else (0, 0, True))

    async def exercise():
        frames, utterances = asyncio.Queue(), asyncio.Queue()
        detector = audio_buffer.TurnDetector(
            threshold=400, soft_threshold=200, soft_start_frames=1, end_silence_frames=2,
        )
        for at, signal in [(10.0, b"\x01\x00" * 160), (10.02, bytes(320)), (10.04, bytes(320))]:
            await frames.put(audio_buffer.CapturedPCM(signal, at))
        await frames.put(None)
        await audio_buffer.capture_remote_audio(frames, utterances, detector)
        first = await utterances.get()
        assert first.at == 10.0
        assert await utterances.get() is None

    asyncio.run(asyncio.wait_for(exercise(), 1))


class ScriptedHerder:
    """The native history is authoritative; receipt loss never resends a question."""

    def __init__(self, *, pending=False):
        self.open_connections = 0
        self.calls = []
        self.pending = pending
        self.read_history = asyncio.Event()
        self.history = [
            {"id": "earlier-question", "role": "user", "text": "Первый вопрос"},
            {"id": "earlier-answer", "role": "assistant", "text": "Не ответ на звонок."},
        ]
        self.ended = ["earlier-answer"]
        self.reads = 0

    def brain(self):
        from universal_userio.voice.agentcall_bridge.herder_dot import HerderDotBrain

        return HerderDotBrain(target="test-instance/session:parent", url="https://herder.example/mcp",
                              token="fixture", call_ref="test-call", connect=self.connect, poll_seconds=0.01)

    def connect(self, _url, _token):
        from contextlib import asynccontextmanager

        @asynccontextmanager
        async def opened():
            self.open_connections += 1
            try:
                yield self.tool
            finally:
                self.open_connections -= 1

        return opened()

    async def tool(self, name, args):
        self.calls.append((name, args.copy()))
        if name == "session_create":
            if len(self.calls) == 1:
                return {"state": "queued", "retry": "safe_same_key", "task_ref": "create-receipt"}
            self.history.append({"role": "user", "id": "user-one", "text": args["prompt"]})
            return {"create": {"effect": "confirmed", "session_ref": "session:call-child"},
                    "prompt": {"native_input_message_id": "session:call-child"}}
        assert args["session_ref"] == "session:call-child"
        if name == "deliver_message":
            self.history += [
                {"id": "user-two", "role": "user", "text": args["message"]},
                {"id": "reply-two", "role": "assistant",
                 "text": "Голос: Второй ответ.\nЧат: Длинные подробности, только в цепочке."},
            ]
            self.ended.append("reply-two")
            return {}  # response lost after the real write
        if name == "deliver_receipt":
            return {"found": True, "state": "confirmed", "session_ref": args["session_ref"],
                    "request_key": args["request_key"], "native_receipt": {"native_id": "user-two"}}
        if name == "session_messages":
            self.reads += 1
            self.read_history.set()
            if not self.pending and self.reads in (1, 2):
                reply = {"id": "reply-one", "role": "assistant",
                         "text": "Пер..." if self.reads == 1 else "Первый ответ."}
                if self.reads == 1:
                    self.history.append(reply)
                else:
                    self.history[-1] = reply
            return {"page": {"messages": [row.copy() for row in self.history],
                             "ended_message_ids": self.ended.copy()}}
        assert name == "session_stop"
        return {"session_ref": args["session_ref"], "effect": "confirmed",
                "hold": "active", "native_interrupt": "acknowledged"}
