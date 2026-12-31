"""The owner calls the phone line: recognition is held, open incidents are known."""
import asyncio
import importlib.util
import json
import sys
import types
from pathlib import Path

from universal_userio.voice.agentcall_bridge import speech_warmup

PATH = Path(__file__).resolve().parents[1] / "src/universal_userio/voice/agentcall_realtime_bridge.py"
spec = importlib.util.spec_from_file_location("voice_owner_incoming_bridge", PATH)
bridge = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = bridge
spec.loader.exec_module(bridge)


class Store:
    def __init__(self, **_kwargs):
        pass

    def list_incidents(self):
        return {"observed_at": "2026-12-27T21:30:00+03:00", "total_in_scope": 1,
                "incidents": [{"id": "inc_1", "title": "Шлюз не отвечает", "state": "open"}]}

    def incident(self, incident_id):
        return {"id": incident_id, "title": "Шлюз не отвечает", "state": "open", "severity": "critical",
                "body": "Три проверки подряд", "session_id": "private"}


def test_open_incidents_become_facts_of_the_call(monkeypatch):
    monkeypatch.setitem(sys.modules, "noticeplace_voice_context", types.SimpleNamespace(NoticePlaceVoiceStore=Store))
    text = bridge.owner_incidents()
    assert "Три проверки подряд" in text and "Шлюз не отвечает" in text
    assert "private" not in text and "inc_1" not in text


def test_an_unreadable_list_is_said_aloud_not_hidden(monkeypatch):
    class Broken(Store):
        def list_incidents(self):
            raise OSError("unreachable")

    monkeypatch.setitem(sys.modules, "noticeplace_voice_context", types.SimpleNamespace(NoticePlaceVoiceStore=Broken))
    assert "не прочитался" in bridge.owner_incidents()


def test_the_hold_names_models_and_time(monkeypatch):
    sent = []
    monkeypatch.setattr(speech_warmup, "_request", lambda url, **kw: sent.append((url, json.loads(kw["data"]))) or (b"{}", ""))
    bridge.hold_recognition()
    assert not sent  # not configured: nothing to hold
    monkeypatch.setenv("AGENTCALL_STT_WARM_URL", "http://127.0.0.1:17654/v1/warm")
    bridge.hold_recognition(models=("large-v3",))
    assert sent == [("http://127.0.0.1:17654/v1/warm", {"models": ["large-v3"], "hold_seconds": 120})]


def test_the_hold_is_renewed_until_the_call_ends(monkeypatch):
    renewed = []

    def hold(**_kwargs):
        renewed.append(1)
        if len(renewed) == 1:
            raise OSError("busy")

    async def scenario():
        task = asyncio.create_task(bridge.keep_recognition_loaded(every=0))
        while len(renewed) < 3:
            await asyncio.sleep(0.01)
        task.cancel()
        await asyncio.gather(task, return_exceptions=True)
        count = len(renewed)
        await asyncio.sleep(0.05)
        assert len(renewed) == count

    monkeypatch.setattr(speech_warmup, "hold_recognition", hold)
    asyncio.run(asyncio.wait_for(scenario(), 5))
