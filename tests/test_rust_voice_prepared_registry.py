"""Actual prepared registry owners; synthetic callbacks only, no calls/providers."""
from dataclasses import replace
from pathlib import Path
from types import SimpleNamespace
import asyncio
import sys
import uuid
from unittest.mock import AsyncMock, Mock, patch

import pytest
import test_voice_engine_fast_agent as fixtures
from test_voice_engine_fast_agent import isolate_voice_engine
from test_rust_voice_gateway_lifecycle import TrackingLifecycle
from universal_userio.matrix_call_worker import bind_prepared


class TrackingRegistry:
    def __init__(self):
        self.entries = {}
        self.events = []

    def put(self, call_id, created, peer, route, payload):
        self.events.append(("put", call_id, created, peer, route))
        self.entries[call_id] = (created, peer, route, payload)

    def get(self, call_id):
        entry = self.entries.get(call_id)
        return entry

    def pop(self, call_id):
        self.events.append(("pop", call_id))
        entry = self.entries.pop(call_id, None)
        return entry

    def consume(self, call_id):
        return self.pop(call_id)

    def contains(self, call_id):
        return call_id in self.entries

    def len(self):
        return len(self.entries)

    def prune(self, now):
        self.events.append(("prune", now))
        expired = [key for key, entry in self.entries.items() if entry[0] < now - 300]
        for key in expired:
            del self.entries[key]
        return len(expired)


def select_native(monkeypatch, states):
    def factory():
        state = TrackingRegistry()
        states.append(state)
        return state
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "rust")
    monkeypatch.setitem(sys.modules, "_userio_core", SimpleNamespace(
        evaluate=lambda _: None, voice_gateway_lifecycle=TrackingLifecycle,
        voice_prepared_registry=factory, speech_pcm_quality=lambda *_: (0, 3200)))


def test_selected_controller_owns_actual_preparation_prune_and_audio_consumption(monkeypatch):
    states = []
    select_native(monkeypatch, states)
    bridge = fixtures.bridge
    config = replace(bridge.BackendConfig.from_environment(),
                     outbound_target="+12025550123", peer_account_ref="fixture-account")
    controller = bridge.CallController(config)
    pcm = b"\xe8\x03" * 30000
    with patch.object(Path, "read_bytes", return_value=b"fixture-wave"), patch.object(
            bridge, "wav_to_native_pcm", return_value=pcm), patch.object(
            bridge, "load_wait_prompts", return_value=(("wait", pcm),)), patch.object(
            bridge.time, "time", return_value=1000.0):
        first = controller.prepare_incoming("+12025550124")["call_id"]
        second = controller.prepare_incoming("+12025550124")["call_id"]
    registry = controller.prepared_calls
    first_entry = registry[first]
    second_entry = registry[second]
    assert first_entry.host_answered_incoming
    assert first_entry.agent_context["call_mode"] == "incoming_guest"
    assert first_entry.account_ref == "fixture-account"
    assert first_entry.peer_label == "+12025550124"
    assert len(registry) == 2
    with patch.object(bridge.time, "time", return_value=1300.0):
        controller._prune()
    assert registry[first] is first_entry
    controller.maintenance("drain")

    async def consume():
        reader = asyncio.StreamReader()
        reader.feed_data(bridge.pack_audiosocket_frame(bridge.UUID_KIND, uuid.UUID(first).bytes))
        writer = AsyncMock()
        writer.close = Mock()

        async def handler(reader, writer, broker, config, owned, **kw):
            assert owned is registry
            assert owned.pop(first, None) is first_entry
            assert owned.pop(first, None) is None

        with patch.object(bridge, "handle_call", side_effect=handler) as actual:
            await controller.accept_audio(reader, writer)
            actual.assert_awaited_once()
    asyncio.run(consume())
    assert first not in registry
    assert registry[second] is second_entry
    with patch.object(bridge.time, "time", return_value=1300.01):
        controller._prune()
    assert second not in registry
    assert controller.maintenance("status")["safe"]
    assert len(states) == 1
    assert ("pop", first) in states[0].events
    assert ("prune", 1300.0) in states[0].events
    assert ("prune", 1300.01) in states[0].events


def test_existing_matrix_and_telegram_refinement_preserves_original_context(monkeypatch):
    states = []
    select_native(monkeypatch, states)
    bridge = fixtures.bridge
    registry = bridge.create_prepared_call_registry()
    key = str(uuid.uuid4())
    original = bridge.PreparedCall("greeting", b"fixture", "", b"", "context",
        {"call_mode": "incoming", "session_id": "fixture-session", "session_harness": "codex"},
        1000.0, account_ref="old", peer_ref="old-peer", peer_label="old-label",
        host_answered_incoming=True)
    registry[key] = original
    matrix = bind_prepared(original, {"history_account_ref": "matrix-account",
                                     "room_id": "fixture-room", "target": "fixture-target"})
    registry[key] = matrix
    telegram = replace(matrix, account_ref="telegram-account", peer_ref="fixture-user",
                       peer_label="new-label")
    registry[key] = telegram
    assert registry[key] is telegram
    assert registry[key].agent_context is original.agent_context
    assert registry[key].greeting_pcm is original.greeting_pcm
    for invalid in (replace(telegram, created_at=1001.0), replace(telegram, context="changed"),
                    replace(telegram, agent_context={"session_id": "foreign"}),
                    replace(telegram, host_answered_incoming=False)):
        with pytest.raises(ValueError):
            registry[key] = invalid
    assert registry[key] is telegram
    assert registry.pop(key) is telegram
    with pytest.raises(KeyError):
        registry.pop(key)
    assert registry.get(key, "missing") == "missing"
    assert len(states) == 1
    puts = [event for event in states[0].events if event[0] == "put"]
    assert [event[2] for event in puts] == [1000.0] * 3
    assert puts[1][3] == ("matrix-account", "fixture-room", "fixture-target")
    assert puts[2][3] == ("telegram-account", "fixture-user", "new-label")
    assert puts[0][4] == puts[1][4] == puts[2][4]

    changed_key = str(uuid.uuid4())
    registry[changed_key] = original
    original.agent_context["opaque-context-fixture"] = "changed-after-insert"
    with pytest.raises(ValueError):
        registry.get(changed_key)
    with pytest.raises(ValueError):
        registry.pop(changed_key)
    assert changed_key not in registry


def test_missing_selected_registry_cannot_open_an_ordinary_map(monkeypatch):
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "rust")
    monkeypatch.setitem(sys.modules, "_userio_core", SimpleNamespace(
        evaluate=lambda _: None, voice_gateway_lifecycle=TrackingLifecycle))
    with pytest.raises(ValueError):
        fixtures.bridge.create_prepared_call_registry()

def test_native_registry_actual_existing_payload(monkeypatch):
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("native extension build gate not requested")
    import _userio_core
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "rust")
    monkeypatch.setitem(sys.modules, "_userio_core", _userio_core)
    bridge = fixtures.bridge
    registry = bridge.create_prepared_call_registry()
    key = str(uuid.uuid4())
    original = bridge.PreparedCall(
        "greeting", b"fixture", "", b"", "context",
        {"call_mode": "incoming", "session_id": "fixture-session"}, 1000.0,
        account_ref="old", peer_ref="old-peer", peer_label="old-label")
    registry[key] = original
    updated = bind_prepared(original, {"history_account_ref": "matrix-account",
                                     "room_id": "fixture-room", "target": "fixture-target"})
    registry[key] = updated
    registry.prune(1300.0)
    assert registry[key] is updated
    with pytest.raises(ValueError):
        registry[key] = replace(updated, context="changed")
    assert registry.pop(key) is updated
    assert registry.pop(key, None) is None
