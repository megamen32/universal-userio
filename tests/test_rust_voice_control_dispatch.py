"""Actual admitted private voice dispatch; all effects are synthetic callbacks."""
import asyncio
import json
import sys
import types
from unittest.mock import AsyncMock,Mock,patch
import pytest
import test_voice_engine_fast_agent as fixtures
from test_voice_engine_fast_agent import isolate_voice_engine
from test_rust_voice_gateway_lifecycle import TrackingLifecycle


def legacy_projection(line):
    request=json.loads(line.decode())
    action=request.get("action")
    if action in {"question_call","question_call_probe"}:return "question",request
    if action in {"matrix_transport","matrix_answer_transport","telegram_transport","prepare_incoming"}:
        return action,request
    return "prepare",request


@pytest.fixture
def selected(monkeypatch):
    seen=[]
    def decoder(line):
        seen.append(line)
        return legacy_projection(line)
    module=types.SimpleNamespace(evaluate=lambda _:None,voice_gateway_lifecycle=TrackingLifecycle,
        voice_control_request=decoder,voice_incoming_caller=lambda _:"fixture-incoming")
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION","rust")
    monkeypatch.setitem(sys.modules,"_userio_core",module)
    controller=fixtures.bridge.CallController(fixtures.bridge.BackendConfig.from_environment(),{})
    return controller,seen,module


async def invoke(controller,frame,*,incoming_only=False):
    reader=asyncio.StreamReader()
    reader.feed_data(frame);reader.feed_eof()
    writer=AsyncMock();writer.write=Mock();writer.close=Mock()
    await controller.accept(reader,writer,incoming_only=incoming_only)
    assert controller.active_admissions==0
    return reader,writer


def test_actual_admitted_native_dispatch_preserves_existing_callbacks_and_request(selected):
    controller,seen,_=selected
    requests=[
        {"action":"question_call_probe","protocol":"fixture"},
        {"action":"question_call","protocol":"fixture","call_id":"fixture"},
        {"action":"matrix_transport","call":{"fixture":1},"identity":{"fixture":True}},
        {"action":"matrix_answer_transport","call":{"fixture":2}},
        {"action":"telegram_transport","call":{"fixture":3}},
        {"action":"prepare_incoming","caller_number":"fixture-caller"},
        {"message":"fixture message","context":"fixture context","agent_context":{"session_id":"fixture"},"repeat":3},
        {"action":"legacy-other","message":"fixture other"},
    ]
    frames=[(json.dumps(request)+"\n").encode() for request in requests]
    async def run():
        question=types.SimpleNamespace(serve=AsyncMock())
        with patch.object(controller,"_question_calls",return_value=question), \
             patch.object(controller,"stream_matrix_transport",new_callable=AsyncMock) as matrix, \
             patch.object(controller,"stream_matrix_answer_transport",new_callable=AsyncMock) as answer, \
             patch.object(controller,"stream_telegram_transport",new_callable=AsyncMock) as telegram, \
             patch.object(controller,"prepare_incoming",return_value={"ok":True,"call_id":"incoming"}) as incoming, \
             patch.object(controller,"prepare",new=AsyncMock(return_value={"ok":True,"call_id":"outbound"})) as prepare:
            receipts=[]
            for frame in frames:
                receipts.append(await invoke(controller,frame))
            assert [call.args[0] for call in question.serve.await_args_list]==requests[:2]
            for callback,index in [(matrix,2),(answer,3),(telegram,4)]:
                callback.assert_awaited_once_with(requests[index],*receipts[index])
                receipts[index][1].close.assert_not_called()  # streaming callback owns its writer
            incoming.assert_called_once_with("fixture-caller", host_route_admitted=False)
            assert prepare.await_args_list[0].args==("fixture message",)
            assert prepare.await_args_list[0].kwargs=={"context":"fixture context","agent_context":{"session_id":"fixture"},"repeat":3}
            assert prepare.await_args_list[1].args==("fixture other",)
            assert prepare.await_args_list[1].kwargs=={"context":"","agent_context":None,"repeat":2}
            for _,writer in receipts[5:]:
                assert json.loads(writer.write.call_args.args[0])["ok"]
                writer.close.assert_called_once()
    asyncio.run(run())
    assert seen==frames


def test_selected_control_missing_or_malformed_never_dispatches(selected):
    controller,seen,module=selected
    async def run():
        with patch.object(controller,"prepare",new_callable=AsyncMock) as prepare, \
             patch.object(controller,"stream_matrix_transport",new_callable=AsyncMock) as matrix:
            for frame in (b"not json\n",b"[]\n",b'{"action": []}\n'):
                _,writer=await invoke(controller,frame)
                assert not json.loads(writer.write.call_args.args[0])["ok"]
            del module.voice_control_request
            _,writer=await invoke(controller,b'{"message":"fixture"}\n')
            assert not json.loads(writer.write.call_args.args[0])["ok"]
            prepare.assert_not_awaited();matrix.assert_not_awaited()
    asyncio.run(run())
    assert len(seen)==3


def test_dedicated_incoming_and_draining_do_not_use_general_dispatch(selected):
    controller,seen,_=selected
    async def run():
        with patch.object(controller,"prepare_incoming",return_value={"ok":True}) as incoming, \
             patch.object(controller,"prepare",new_callable=AsyncMock) as prepare:
            _,writer=await invoke(controller,b'{"action":"prepare_incoming"}\n',incoming_only=True)
            assert json.loads(writer.write.call_args.args[0])["ok"]
            incoming.assert_called_once_with("fixture-incoming", host_route_admitted=True)
            controller.maintenance("drain")
            _,writer=await invoke(controller,b'{"message":"fixture"}\n')
            assert json.loads(writer.write.call_args.args[0])["error"]=="voice_admission_draining"
            prepare.assert_not_awaited()
    asyncio.run(run())
    assert seen==[]
