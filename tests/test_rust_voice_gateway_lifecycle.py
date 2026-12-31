"""Selected voice lifecycle through actual existing callbacks; synthetic only."""
from types import SimpleNamespace
import asyncio
import json
import sys
from unittest.mock import AsyncMock, Mock, patch

import pytest
import test_voice_engine_fast_agent as fixtures
from test_voice_engine_fast_agent import isolate_voice_engine
from test_voice_drain_handoff import (
    exercise_drain, test_maintenance_socket_reports_busy_and_safe as exercise_maintenance_socket,
)


class TrackingLifecycle:
    def __init__(self):
        self.draining = False
        self.active_admissions = 0
        self.active_audio = 0
        self.events = []
        self.transport = None
        self.transport_sequence = 0

    def maintenance(self, action, prepared):
        self.events.append(("maintenance", action, prepared))
        if action == "drain":
            self.draining = True
        elif action == "open":
            self.draining = False
        elif action != "status":
            raise ValueError("unsupported maintenance action")
        return (self.draining, self.active_admissions, self.active_audio,
                prepared, self.draining and not (self.active_admissions or self.active_audio or prepared))

    def begin_admission(self):
        admitted = not self.draining
        self.events.append(("begin_admission", admitted))
        if admitted:
            self.active_admissions += 1
        return admitted

    def end_admission(self):
        self.events.append(("end_admission",))
        self.active_admissions -= 1

    def begin_audio(self):
        self.events.append(("begin_audio",))
        self.active_audio += 1

    def end_audio(self):
        self.events.append(("end_audio",))
        self.active_audio -= 1

    def allows_audio(self, prepared):
        admitted = not self.draining or prepared
        self.events.append(("allows_audio", prepared, admitted))
        return admitted

    def acquire_transport(self, kind):
        if self.transport is not None:
            return None
        self.transport_sequence += 1
        self.transport = self.transport_sequence
        return self.transport

    def release_transport(self, token):
        assert self.transport == token
        self.transport = None


def selected_factory(monkeypatch, states):
    def factory():
        state = TrackingLifecycle()
        states.append(state)
        return state
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "rust")
    def control(frame):
        request=json.loads(frame.decode())
        action=request.get("action")
        route=("question" if action in {"question_call","question_call_probe"} else
               action if action in {"matrix_transport","matrix_answer_transport","telegram_transport","prepare_incoming"} else "prepare")
        return route,request
    monkeypatch.setitem(sys.modules, "_userio_core", SimpleNamespace(
        evaluate=lambda _: None, voice_gateway_lifecycle=factory,voice_control_request=control,voice_transport_frame=lambda *_: True))


def test_selected_lifecycle_controls_real_drain_and_maintenance_socket(monkeypatch, tmp_path):
    states = []
    selected_factory(monkeypatch, states)
    asyncio.run(exercise_drain())
    exercise_maintenance_socket(tmp_path)
    assert len(states) == 2
    state, maintenance = states
    assert state.events.count(("begin_admission", True)) == 1
    assert state.events.count(("begin_admission", False)) == 2
    assert state.events.count(("end_admission",)) == 1
    assert ("allows_audio", True, True) in state.events
    assert ("allows_audio", False, False) in state.events
    assert state.events.count(("begin_audio",)) == state.events.count(("end_audio",)) == 2
    assert state.active_admissions == state.active_audio == 0
    assert maintenance.events == [("maintenance", "drain", 0), ("maintenance", "status", 0),
                                  ("maintenance", "open", 0)]


def test_selected_missing_lifecycle_cannot_open_gateway(monkeypatch):
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "rust")
    monkeypatch.setitem(sys.modules, "_userio_core", SimpleNamespace(evaluate=lambda _: None))
    with pytest.raises(ValueError):
        fixtures.bridge.CallController(fixtures.bridge.BackendConfig.from_environment(), {})


def test_selected_admission_cancel_releases_native_counter(monkeypatch):
    states = []
    selected_factory(monkeypatch, states)
    async def exercise():
        controller = fixtures.bridge.CallController(fixtures.bridge.BackendConfig.from_environment(), {})
        reader=asyncio.StreamReader()
        reader.feed_data(b'{"action":"matrix_transport"}\n')
        writer=AsyncMock()
        writer.write=Mock()
        writer.close=Mock()
        started=asyncio.Event()
        async def running(*args):
            started.set()
            await asyncio.Event().wait()
        with patch.object(controller,"stream_matrix_transport",side_effect=running):
            task=asyncio.create_task(controller.accept(reader,writer))
            await started.wait()
            assert controller.maintenance("drain")["admissions"] == 1
            task.cancel()
            with pytest.raises(asyncio.CancelledError):
                await task
        assert controller.maintenance("status")["safe"] is True
    asyncio.run(exercise())
    assert len(states) == 1
    assert ("begin_admission",True) in states[0].events
    assert states[0].events.count(("end_admission",)) == 1

def test_native_lifecycle_actual_existing_callbacks(monkeypatch, tmp_path):
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("native extension build gate not requested")
    import _userio_core
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "rust")
    monkeypatch.setitem(sys.modules, "_userio_core", _userio_core)
    asyncio.run(exercise_drain())
    exercise_maintenance_socket(tmp_path)
