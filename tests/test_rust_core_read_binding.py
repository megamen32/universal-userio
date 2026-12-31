"""Registry entry-point checks; fake binder by default, native gate explicit."""
import json
from pathlib import Path
import sys
from types import SimpleNamespace

import pytest

from universal_userio.connector_contract import ConnectorError, ConnectorRegistry

FIXTURE = Path(__file__).resolve().parents[1] / "rust/userio-core/tests/fixtures/read_contract_v1.json"
CASES = json.loads(FIXTURE.read_text())["cases"]
ENV = "USERIO_CORE_READ_VALIDATION"
MODULE = "_userio_core"

class Connector:
    def __init__(self, case):
        self.case = case
        self.calls = []

    def capabilities(self):
        return [self.case["operation"]]

    def execute(self, request):
        self.calls.append(request)
        return {"version":1,"request_id":request["request_id"],"ok":True,"result":self.case["result"]}

def with_discovery_projection(evaluate):
    """The synthetic read-result fixture supplies a separate valid discovery reply."""
    def selected(raw):
        request=json.loads(raw)
        if request["operation"]=="connector.normalize_capabilities":
            values=request["input"]["capabilities"]
            return json.dumps({"version":1,"request_id":request["request_id"],"ok":True,
                               "result":{"valid":True,"capabilities":sorted(set(values))}}).encode()
        return evaluate(raw)
    return selected

def registry(monkeypatch, case, evaluate, mode="rust"):
    connector = Connector(case)
    monkeypatch.setenv(ENV, mode)
    monkeypatch.setenv("USERIO_CONNECTORS_V1", json.dumps(
        [{"user_id":"owner","account_ref":case["account_ref"],"adapter":"fixture"}]))
    monkeypatch.setitem(sys.modules, MODULE, SimpleNamespace(evaluate=evaluate))
    return ConnectorRegistry.from_environment({"fixture":lambda *_:connector}), connector

def call(registry, case, user="owner"):
    method = registry.read if case["operation"] == "channels.read" else registry.history
    return method(user, case["account_ref"], case["target"])

def envelope(request, valid):
    return {"version":1,"request_id":request["request_id"],"ok":True,"result":{"valid":valid}}

@pytest.mark.parametrize("case", CASES, ids=lambda c:c["name"])
def test_selected_binder_through_registry(monkeypatch, case):
    seen = []
    def evaluate(raw):
        assert type(raw) is bytes
        req = json.loads(raw)
        expected = {"target":case["target"],"result":case["result"]}
        if case["operation"] == "channels.read":
            op = "read.validate_one"
        else:
            op = "history.validate_stored"
            expected["account_ref"] = case["account_ref"]
        assert req == {"version":1,"request_id":req["request_id"],"operation":op,"input":expected}
        seen.append(req)
        return json.dumps(envelope(req, case["valid"])).encode()
    reg, connector = registry(monkeypatch, case, with_discovery_projection(evaluate))
    if case["valid"]:
        assert call(reg,case) is case["result"]
    else:
        with pytest.raises(ConnectorError,match="^unknown$"):
            call(reg,case)
    # execute() rejects non-object result earlier, before either validator.
    assert len(seen) == int(isinstance(case["result"],dict))
    assert len(connector.calls) == 1

VALID = next(c for c in CASES if c["valid"] and c["operation"]=="channels.read")
HISTORY = next(c for c in CASES if c["valid"] and c["operation"]=="history")

@pytest.mark.parametrize("failure", ["reject","exception","malformed","wrong_id","wrong_version","extra","nonbool","error","list"])
def test_native_reject_or_failure_never_falls_back(monkeypatch, failure):
    def evaluate(raw):
        req = json.loads(raw)
        if failure == "exception": raise RuntimeError("PRIVATE")
        if failure == "malformed": return b"not-json"
        if failure == "list": return b"[]"
        data = envelope(req, failure != "reject")
        if failure == "wrong_id": data["request_id"] += "x"
        if failure == "wrong_version": data["version"] = True
        if failure == "extra": data["extra"] = True
        if failure == "nonbool": data["result"]["valid"] = 1
        if failure == "error": data = {"version":1,"request_id":req["request_id"],"ok":False,"error":{"code":"PRIVATE"}}
        return json.dumps(data).encode()
    reg, connector = registry(monkeypatch, VALID, with_discovery_projection(evaluate))
    with pytest.raises(ConnectorError,match="^unknown$"):
        call(reg,VALID)
    assert len(connector.calls) == 1

def test_explicit_python_rollback_does_not_require_binding(monkeypatch):
    def fail(_): raise AssertionError("native not selected")
    _, connector = registry(monkeypatch, VALID, fail, "python")
    monkeypatch.setitem(sys.modules, MODULE, None)
    reg = ConnectorRegistry.from_environment({"fixture": lambda *_: connector})
    assert call(reg, VALID) is VALID["result"]
    assert len(connector.calls) == 1


def test_absent_mode_selects_rust_through_registry(monkeypatch):
    seen = []

    def evaluate(raw):
        req = json.loads(raw)
        seen.append(req["operation"])
        return json.dumps(envelope(req, True)).encode()

    _, connector = registry(monkeypatch, VALID, with_discovery_projection(evaluate))
    monkeypatch.delenv(ENV)
    reg = ConnectorRegistry.from_environment({"fixture": lambda *_: connector})
    assert call(reg, VALID) is VALID["result"]
    assert seen == ["read.validate_one"]
    assert len(connector.calls) == 1


@pytest.mark.parametrize("mode", [None, "rust"])
def test_missing_default_or_explicit_rust_binding_fails_before_connector(monkeypatch, mode):
    monkeypatch.setenv("USERIO_CONNECTORS_V1", "[]")
    if mode is None:
        monkeypatch.delenv(ENV)
    else:
        monkeypatch.setenv(ENV, mode)
    monkeypatch.setitem(sys.modules, MODULE, None)
    with pytest.raises(RuntimeError, match="rust_core_binding_unavailable"):
        ConnectorRegistry.from_environment()


def test_invalid_mode_is_not_a_fallback(monkeypatch):
    monkeypatch.setenv("USERIO_CONNECTORS_V1", "[]")
    monkeypatch.setenv(ENV, "typo")
    with pytest.raises(ValueError, match="invalid_core_read_validation"):
        ConnectorRegistry.from_environment()

def test_owner_scope_and_history_unsupported_stay_outside_binding(monkeypatch):
    def fail(_): raise AssertionError("not a validation request")
    reg,connector=registry(monkeypatch,VALID,with_discovery_projection(fail))
    with pytest.raises(ConnectorError,match="unavailable"):
        call(reg,VALID,user="foreign")
    assert connector.calls==[]
    assert call(reg,{**HISTORY,"account_ref":VALID["account_ref"]}) is None
    assert connector.calls==[]

def test_actual_native_extension_when_explicitly_requested(monkeypatch):
    # CI runs this with a built extension and USERIO_TEST_NATIVE_CORE=1.
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("native extension build gate not requested")
    import _userio_core
    for case in CASES:
        _, connector = registry(monkeypatch, case, _userio_core.evaluate)
        monkeypatch.delenv(ENV)
        reg = ConnectorRegistry.from_environment({"fixture": lambda *_: connector})
        if case["valid"]:
            assert call(reg,case) is case["result"]
        else:
            with pytest.raises(ConnectorError,match="^unknown$"):
                call(reg,case)

def test_public_mcp_scope_before_native_validation(monkeypatch,tmp_path):
    from universal_userio.contracts import InboxMessage,UserPrincipal
    from universal_userio.mcp_surface import UserIOMcpSurface
    from universal_userio.service import UserIOService
    from universal_userio.store import SQLiteUserIOStore

    store = SQLiteUserIOStore(tmp_path/"store.sqlite3")
    service = UserIOService(store,None,None)
    owner = store.owner().user_id
    account = "synthetic-account"
    store.register_account(account_id=account,provider="unseen",display_name="Synthetic",
                           can_read=True,can_reply=False,credential_ref="synthetic")
    chat,_=service.receive(InboxMessage("unseen","message-1","Synthetic","offline",1),route_id="unseen")
    store.set_conversation_account(chat,account)
    case={**VALID,"target":{"chat_id":chat},"result":{"chat":{"id":chat}},"account_ref":account}
    connector=Connector(case)
    seen=[]
    def evaluate(raw):
        req=json.loads(raw)
        seen.append(req)
        return json.dumps(envelope(req,True)).encode()
    monkeypatch.setenv(ENV,"rust")
    monkeypatch.setenv("USERIO_CONNECTORS_V1",json.dumps([
        {"user_id":owner,"account_ref":account,"adapter":"fixture"}]))
    monkeypatch.setitem(sys.modules,MODULE,SimpleNamespace(evaluate=with_discovery_projection(evaluate)))
    service.connector_registry=ConnectorRegistry.from_environment({"fixture":lambda *_:connector})
    denied=UserPrincipal(owner,"qa","user",messenger_accounts=("another",),
        messenger_grants=({"account_ref":"another","access":"read_only","chats":None},))
    result=UserIOMcpSurface(store,service,denied).dispatch("userio.channels.read",
        {"channel":"unseen","chat_id":chat})
    assert not result["ok"] and not seen and not connector.calls
    allowed=UserPrincipal(owner,"qa","user",messenger_accounts=(account,),
        messenger_grants=({"account_ref":account,"access":"read_only","chats":None},))
    result=UserIOMcpSurface(store,service,allowed).dispatch("userio.channels.read",
        {"channel":"unseen","chat_id":chat})
    assert result["chat"]["id"]==chat
    assert len(seen)==len(connector.calls)==1

def test_selection_frozen_and_non_json_rejected(monkeypatch):
    seen=[]
    def evaluate(raw):
        req=json.loads(raw)
        seen.append(req)
        return json.dumps(envelope(req,False)).encode()
    reg,connector=registry(monkeypatch,VALID,with_discovery_projection(evaluate))
    monkeypatch.setenv(ENV,"python")
    with pytest.raises(ConnectorError,match="^unknown$"):
        call(reg,VALID)
    assert len(seen)==1
    # Malformed values never leak into native parsing or the legacy validator.
    connector.case={**VALID,"result":{"chat":{"private":float("nan")}}}
    with pytest.raises(ConnectorError,match="^unknown$"):
        call(reg,VALID)
    assert len(seen)==1 and len(connector.calls)==2

def test_actual_native_shared_command_fixtures_when_explicitly_requested():
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("native extension build gate not requested")
    import _userio_core
    from test_rust_delivery_state_reference import shared_wire_cases
    rows=shared_wire_cases()
    assert len(rows)==145
    for request,expected in rows:
        result=json.loads(_userio_core.evaluate(json.dumps(request,ensure_ascii=False).encode()))
        assert result==expected, request["request_id"]


# Include actual question dispatch in the existing compiled-extension gate;
# the runtime fixture uses only temporary SQLite and no provider effects.
from test_question_runtime_adapter import context as question_context, check_actual_acquire_uses_selected_core, check_actual_completion_uses_selected_core


def test_compiled_question_acquire_dispatch(question_context):
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("native extension build gate not requested")
    import _userio_core
    check_actual_acquire_uses_selected_core(question_context, _userio_core.evaluate)

def test_compiled_question_completion_dispatch(question_context):
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("native extension build gate not requested")
    import _userio_core
    check_actual_completion_uses_selected_core(question_context, _userio_core.evaluate)

def test_compiled_attachment_presentation_dispatch(tmp_path, monkeypatch):
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("native extension build gate not requested")
    import _userio_core
    from test_mcp_files import check_actual_attachment_presentation, check_attachment_presentation_matrix
    check_attachment_presentation_matrix(_userio_core.evaluate)
    check_actual_attachment_presentation(tmp_path, monkeypatch, _userio_core.evaluate)

def test_actual_native_live_history_identity_when_explicit_gate(tmp_path, monkeypatch):
    import os
    from universal_userio.connector_live_history import unique_live_history_ids
    from test_live_history_identity_core import ALIASES, ACCOUNT, SEED, fixture_rows, world
    if os.environ.get('USERIO_TEST_NATIVE_CORE') != '1':
        pytest.skip('native extension build gate not requested')
    import _userio_core
    for row in fixture_rows():
        assert unique_live_history_ids(row['identities'], evaluator=_userio_core.evaluate) is row['valid']
    store, api, chat, connector = world(tmp_path, monkeypatch, ALIASES, evaluator=_userio_core.evaluate)
    try:
        with pytest.raises(ValueError, match='invalid_provider_history'):
            api.history(ACCOUNT, chat, limit=2, refresh=True)
        assert len(connector.calls) == 1
        assert [row[0] for row in store._connection.execute('SELECT message_id FROM messages')] == [SEED]
    finally:
        store.close()

def test_compiled_collect_result_page(tmp_path, monkeypatch):
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("native extension build gate not requested")
    import _userio_core
    from test_collect import check_collect_result_page
    check_collect_result_page(tmp_path, monkeypatch, _userio_core.evaluate)


def test_actual_native_read_error_classification_when_explicit_gate():
    import os
    if os.environ.get('USERIO_TEST_NATIVE_CORE') != '1':
        pytest.skip('native extension build gate not requested')
    import _userio_core
    from test_connector_read_error_core import Connector as ErrorConnector, fixture_rows
    for row in fixture_rows():
        request = {'version':1,'request_id':row['id'],'operation':'read.normalize_error','input':row['input']}
        response = json.loads(_userio_core.evaluate(json.dumps(request).encode()))
        assert response == {'version':1,'request_id':row['id'],'ok':True,'result':row['expected']}
        connector = ErrorConnector(row['input'])
        registry = ConnectorRegistry({('user','account'):[connector]},read_evaluator=_userio_core.evaluate)
        with pytest.raises(ConnectorError) as error:
            registry.read('user','account',{'chat_id':'fixture'})
        assert {'code':str(error.value),'effect':error.value.effect} == row['expected']
        assert len(connector.calls) == 1


def test_actual_native_chat_list_summary_when_explicit_gate(tmp_path,monkeypatch):
    import os
    if os.environ.get('USERIO_TEST_NATIVE_CORE') != '1':
        pytest.skip('native extension build gate not requested')
    import _userio_core
    from test_chatgpt_read_summary_core import Cdp, fixture_rows, web_fixture
    from universal_userio.adapters import ChatGPTCDPChannelAdapter
    from universal_userio.store import SQLiteUserIOStore
    for row in fixture_rows():
        request = {'version':1,'request_id':row['id'],'operation':'read.project_chat_summary','input':row['input']}
        assert json.loads(_userio_core.evaluate(json.dumps(request).encode())) == {
            'version':1,'request_id':row['id'],'ok':True,'result':row['result']}
    store = SQLiteUserIOStore(tmp_path/'state.sqlite')
    store._core_read_evaluator = _userio_core.evaluate
    try:
        adapter = ChatGPTCDPChannelAdapter(store,None,store.owner().user_id,
                                          client=Cdp([{'chatRef':'opaque_ref','preview':'😀'*501,'unread':True}]))
        assert adapter.list()[0]['last_message_snippet'] == '😀'*500
        web,calls,cache = web_fixture(store,monkeypatch,[{'id':{'foreign':'id'}}])
        with pytest.raises(RuntimeError,match='chat identity'):
            web.list()
        assert len(calls) == 1 and cache == {}
    finally:
        store.close()



def test_actual_native_registered_http_display_metadata(tmp_path):
    import os
    if os.environ.get('USERIO_TEST_NATIVE_CORE') != '1':
        pytest.skip('native extension build gate not requested')
    import _userio_core
    from test_http_api_max_attachments import check_other_registered_provider_http_metadata_and_raw
    from universal_userio.http_api import _project_attachment_metadata
    check_other_registered_provider_http_metadata_and_raw(tmp_path,_userio_core.evaluate)
    for metadata in [
        {'filename':'файл.txt','content_type':'text/plain','size':0,'provider_url':'discard'},
        {'filename':'','content_type':'','size':2**100},
        {'filename':'file','content_type':'text/plain','size':True},
        {'filename':'file','content_type':'text/plain','size':-1},
        {'filename':['file'],'content_type':'text/plain','size':1},
        {'filename':'file','content_type':None,'size':1},
    ]:
        assert _project_attachment_metadata(metadata,evaluator=_userio_core.evaluate) == _project_attachment_metadata(metadata)


def test_compiled_mail_display_through_actual_gmail_ingress(tmp_path, monkeypatch):
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("native extension build gate not requested")
    import _userio_core
    from test_mail_display_core import check_actual_mail_display
    check_actual_mail_display(tmp_path, monkeypatch, _userio_core.evaluate)


def test_compiled_stored_chat_fields_list_consumers(tmp_path, monkeypatch):
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("native extension build gate not requested")
    import _userio_core
    from test_stored_chat_fields_core import check_stored_chat_fields_consumers
    check_stored_chat_fields_consumers(tmp_path, monkeypatch, _userio_core.evaluate)


def test_compiled_archive_timeline_actual_consumer(monkeypatch):
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("native extension build gate not requested")
    import _userio_core
    from test_archive_timeline_core import ArchiveTimelineCore
    from universal_userio.voice import agentcall_recording_transcribe as timeline
    fixture = ArchiveTimelineCore()
    fixture.setUp()
    monkeypatch.setattr(timeline, "_timeline_read_evaluator", lambda: _userio_core.evaluate)
    assert timeline.timeline_rows(fixture.tracks) == fixture.expected

def test_native_voice_incoming_caller_actual_abi():
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("native extension build gate not requested")
    import _userio_core
    decode = _userio_core.voice_incoming_caller
    raw = b'{"action":"prepare_incoming","caller_number":"fixture","host_route_admitted":true}\n'
    assert decode(raw) == "fixture"
    assert decode(raw[:-1]) == "fixture"
    with pytest.raises(ValueError,match="incoming socket only prepares"):
        decode(b'{"action":"matrix_transport"}\n')
    for invalid in (b"{}", b"{", b'{"action":"prepare_incoming","caller_number":42}',
                    b"{}\n{}\n", b" "*65537):
        with pytest.raises(ValueError):
            decode(invalid)

def test_native_voice_gateway_lifecycle_actual_abi():
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("native extension build gate not requested")
    import _userio_core
    state = _userio_core.voice_gateway_lifecycle()
    assert state.begin_admission() is True
    assert state.maintenance("drain", 1) == (True, 1, 0, 1, False)
    assert state.begin_admission() is False
    state.end_admission()
    state.begin_audio()
    assert state.allows_audio(True) is True
    assert state.allows_audio(False) is False
    assert state.maintenance("status", 0) == (True, 0, 1, 0, False)
    state.end_audio()
    assert state.maintenance("status", 0) == (True, 0, 0, 0, True)
    assert state.maintenance("open", 0) == (False, 0, 0, 0, False)
    with pytest.raises(RuntimeError):
        state.end_audio()
    with pytest.raises(ValueError):
        state.maintenance("drain", 0)

def test_native_voice_prepared_registry_actual_abi():
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("native extension build gate not requested")
    import _userio_core
    registry = _userio_core.voice_prepared_registry()
    call_id = "11111111-2222-4333-8444-555555555555"
    peer = ("fixture-account", "fixture-peer", "fixture-label")
    route = ("session", "codex", "incoming", None, None, True, False, "a"*64)
    payload = object()
    registry.put(call_id, 1000.0, peer, route, payload)
    assert registry.get(call_id) == (1000.0, peer, route, payload)
    assert registry.prune(1300.0) == 0
    with pytest.raises(ValueError):
        registry.put(call_id, 1001.0, peer, route, object())
    with pytest.raises(ValueError):
        registry.put(call_id, 1000.0, peer, ("foreign", *route[1:]), object())
    updated = ("matrix-account", "matrix-room", "matrix-label")
    new_payload = object()
    registry.put(call_id, 1000.0, updated, route, new_payload)
    assert registry.pop(call_id) == (1000.0, updated, route, new_payload)
    assert registry.pop(call_id) is None
    assert registry.len() == 0

def test_native_voice_speech_pcm_actual_abi():
    import os
    import struct
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("native extension build gate not requested")
    import _userio_core
    def chunk(tag, payload):
        return tag+len(payload).to_bytes(4,"little")+payload+bytes(len(payload)%2)
    def riff(*chunks):
        payload=b"WAVE"+b"".join(chunks)
        return b"RIFF"+len(payload).to_bytes(4,"little")+payload
    fmt=struct.pack("<HHIIHH",1,1,8000,8000,1,8)
    content=riff(chunk(b"JUNK",b"x"),chunk(b"fmt ",fmt),chunk(b"data",bytes([128,255,0,127])))
    assert _userio_core.speech_wav_decode(content)==(struct.pack("<hhhh",-32768,-256,0,32512),8000)
    stereo=struct.pack("<hhhh",-1,0,32767,-32768)
    fmt=struct.pack("<HHIIHH",1,2,12000,48000,4,16)
    content=riff(chunk(b"fmt ",fmt),chunk(b"data",stereo))
    assert _userio_core.speech_wav_decode(content)==(struct.pack("<hh",-1,-1),12000)
    with pytest.raises(ValueError):
        _userio_core.speech_wav_decode(content[:-1])
    checked=struct.pack("<h",200)*1600
    assert _userio_core.speech_pcm_quality(len(checked),checked,1) == (0,3200)
    assert _userio_core.speech_pcm_quality(len(checked)+1,checked,1) == (2,3200)
    assert _userio_core.speech_pcm_quality(3198,checked[:-2],1) == (1,3200)


def test_native_speech_pcm_resample_matches_streaming_audioop():
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("explicit native extension test")
    import audioop
    import struct
    import _userio_core
    state = None
    for samples, source, target in [([-32768,-1,0,1,32767],2,3),([],2,3),
                                     ([12,-12],2,3),([7,-7,4],7,3),
                                     ([100,-200,300],48000,8000)]:
        data = struct.pack("<" + "h"*len(samples), *samples)
        expected = audioop.ratecv(data,2,1,source,target,state)
        actual = _userio_core.speech_pcm_resample(data,source,target,state)
        assert actual == expected
        state = actual[1]
    for args in [(b"x",8000,48000,None),(b"",0,8000,None),
                 (b"",8000,48000,(0,((0,0),)))]:
        with pytest.raises(ValueError):
            _userio_core.speech_pcm_resample(*args)


def test_native_fixed_speech_cache_keeps_original_asset_metadata():
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("explicit native extension test")
    import _userio_core
    cache = _userio_core.voice_fixed_speech_cache()
    assert not cache.contains("prompt")
    assert cache.get("prompt") is None
    cache.put("prompt",b"\x01\x00",192000,None)
    with pytest.raises(ValueError):
        cache.put("prompt",b"\x02\x00",192000,1.0)
    assert cache.get("prompt") == (b"\x01\x00",192000,None)
    cache.put("prompt",b"\x03\x00",8000,1.2)
    assert cache.get("prompt") == (b"\x03\x00",8000,1.2)
    assert cache.length() == 1
    assert cache.remove("prompt")
    assert cache.length() == 0


def test_native_wait_manifest_preserves_order_and_refuses_malformed_rows():
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("explicit native extension test")
    import _userio_core
    rows = [{"text":f"Ждём {i}","file":f"nested/{i}.wav","ignored":True} for i in range(30)]
    assert _userio_core.speech_wait_manifest(json.dumps(rows)) == [
        (row["text"],row["file"]) for row in rows]
    with pytest.raises(ValueError,match="expected 30"):
        _userio_core.speech_wait_manifest(json.dumps(rows[:-1]))
    rows[-1]["file"] = None
    with pytest.raises(ValueError):
        _userio_core.speech_wait_manifest(json.dumps(rows))


def test_native_playback_packets_are_exact_across_chunks():
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("explicit native extension test")
    import _userio_core
    p = _userio_core.voice_playback_packetizer(8000)
    p.push(b"a"*160)
    assert p.next_packet() is None
    p.push(b"b"*320)
    assert p.next_packet() == b"\x10\x01\x40"+b"a"*160+b"b"*160
    assert p.next_packet() is None
    assert p.finish_packet() == b"\x10\x01\x40"+b"b"*160+bytes(160)
    assert p.finish_packet() is None
    with pytest.raises(ValueError):
        p.push(b"c")
    with pytest.raises(ValueError):
        _userio_core.voice_playback_packetizer(22050)


def test_native_incoming_media_keeps_independent_states_and_redaction():
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("explicit native extension test")
    import _userio_core
    import struct
    media=_userio_core.voice_incoming_media()
    data=struct.pack("<5h",100,200,300,400,500)
    assert media.classify(0)==0 and media.classify(0x16)==48000 and media.classify(5) is None
    assert media.redact(data,48000,False)==(data,None)
    assert media.archive(data,48000,16000)==struct.pack("<2h",100,400)
    assert media.recognition(data,48000)==struct.pack("<h",100)
    clean,monitor=media.redact(struct.pack("<2h",600,700),48000,True)
    assert clean==bytes(4) and monitor==struct.pack("<h",600)
    assert media.archive(clean,48000,16000)==bytes(2)
    assert media.recognition(clean,48000)==bytes(2)
    assert media.partial(b"abc",True)==bytes(2)
    assert media.partial(b"abc",False)==b"ab"


def test_native_origin_receipt_requires_watched_actual_consume():
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("explicit native extension test")
    import _userio_core
    registry=_userio_core.voice_prepared_registry()
    key="11111111-2222-4333-8444-555555555555"
    peer=("fixture-account","fixture-peer","fixture-label")
    route=("session","codex","owner",None,None,False,False,"a"*64)
    payload=object()
    registry.put(key,1000.,peer,route,payload)
    registry.begin_origin(key)
    assert registry.pop(key) == (1000.,peer,route,payload)
    assert registry.poll_origin(key)==2
    registry.end_origin(key)
    registry.put(key,1000.,peer,route,payload)
    registry.begin_origin(key)
    for _ in range(70):
        assert registry.poll_origin(key)==0
    assert registry.consume(key)==(1000.,peer,route,payload)
    assert registry.consume(key) is None
    assert registry.poll_origin(key)==1
    registry.end_origin(key)


def test_native_recognition_state_serial_carry_and_evidence():
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("explicit native extension test")
    import _userio_core
    state=_userio_core.voice_recognition_state()
    assert state.append(b"ab",1.0)==b"ab"
    state.elapsed(0.25)
    assert state.separate(2.5,0) is None
    assert state.append(b"cd",1.1)==b"abcd"
    state.elapsed(0.5)
    assert state.next_utterance()==1
    assert state.take_recognized()==(1.1,0.75,1.0)
    assert state.snapshot()==b""
    state.append(b"ef",3.0)
    assert state.separate(4.50001,0)==b"ef"
    assert state.next_evidence()==0
    assert state.next_evidence()==1
    state.append(bytes(640000),None)
    assert not state.saturated()
    state.append(b"xx",None)
    assert state.saturated()


def test_native_stt_http_refuses_unproven_routes_before_network():
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("explicit native extension test")
    import _userio_core
    # Deliberately invalid pre-dispatch inputs, never a socket call.
    boundary="agentcall-"+"a"*32
    with pytest.raises(ValueError):
        _userio_core.speech_stt_http("https://fixture.invalid/transcribe","key","model","ru",boundary,b"fixture",1.0)
    with pytest.raises(ValueError):
        _userio_core.speech_stt_http("http://fixture.invalid/transcribe","key","model","ru","bad",b"fixture",1.0)


def test_native_stt_stream_refuses_unproven_routes_before_network():
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("explicit native extension test")
    import _userio_core
    boundary="agentcall-"+"a"*32
    with pytest.raises(ValueError):
        _userio_core.speech_stt_http_stream("https://fixture.invalid/transcribe","key","model","ru",boundary,b"fixture",1.0)
    with pytest.raises(ValueError):
        _userio_core.speech_stt_http_stream("http://fixture.invalid/transcribe","key","model","ru","bad",b"fixture",1.0)


def test_native_qwen_warm_http_refuses_unproven_routes_before_network():
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("explicit native extension test")
    import _userio_core
    with pytest.raises(ValueError):
        _userio_core.speech_warm_tts_http("https://fixture.invalid/synthesize","fixture","engine",1.0)
    with pytest.raises(ValueError):
        _userio_core.speech_warm_tts_http("http://fixture.invalid/synthesize","fixture","engine",0.0)


def test_native_qwen_site_http_refuses_unproven_routes_before_network():
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("explicit native extension test")
    import _userio_core
    with pytest.raises(ValueError):
        _userio_core.speech_qwen_site_http("https://fixture.invalid/site","fixture","engine","uid",1.0)
    with pytest.raises(ValueError):
        _userio_core.speech_qwen_site_http("http://fixture.invalid/site","fixture","engine","uid\r\n",1.0)


def test_native_voice_https_malformed_ca_refuses_before_network():
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("explicit native extension test")
    import _userio_core
    bad=b"not a configured CA"
    boundary="agentcall-"+"a"*32
    with pytest.raises(ValueError):
        _userio_core.speech_stt_http("https://fixture.invalid/transcribe","key","model","ru",boundary,b"fixture",1.0,bad)
    with pytest.raises(ValueError):
        _userio_core.speech_stt_http_stream("https://fixture.invalid/transcribe","key","model","ru",boundary,b"fixture",1.0,bad)
    with pytest.raises(ValueError):
        _userio_core.speech_warm_tts_http("https://fixture.invalid/synthesize","fixture","engine",1.0,bad)
    with pytest.raises(ValueError):
        _userio_core.speech_qwen_site_http("https://fixture.invalid/site","fixture","engine","uid",1.0,bad)


def test_native_minimax_tts_unproven_https_and_invalid_ca_refuse_before_network():
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("explicit native extension test")
    import _userio_core
    with pytest.raises(ValueError):
        _userio_core.speech_minimax_tts_http("https://fixture.invalid/minimax","key","model","voice","fixture",1.0)
    with pytest.raises(ValueError):
        _userio_core.speech_minimax_tts_http("https://fixture.invalid/minimax","key","model","voice","fixture",1.0,b"bad CA")


def test_native_voice_llm_unproven_https_and_invalid_mode_refuse_before_network():
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("explicit native extension test")
    import _userio_core
    with pytest.raises(ValueError):
        _userio_core.voice_llm_reply_http("https://fixture.invalid/chat","key","ollama","model",[("user","fixture")],1,"high",1.0)
    with pytest.raises(ValueError):
        _userio_core.voice_llm_reply_http("http://fixture.invalid/chat","key","invalid","model",[("user","fixture")],1,"high",1.0)
    with pytest.raises(ValueError):
        _userio_core.voice_llm_warm_http("https://fixture.invalid/generate","model",1.0)


def test_native_voice_control_dispatch_preserves_existing_route_and_fields():
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("explicit native extension test")
    import _userio_core
    request={"action":"matrix_transport","call":{"fixture":1},"claimed_owner":True}
    assert _userio_core.voice_control_request(json.dumps(request).encode()+b"\n")==("matrix_transport",request)
    assert _userio_core.voice_control_request(b'{"message":"fixture"}')==("prepare",{"message":"fixture"})
    assert _userio_core.voice_control_request(b'{"action":"question_call_probe"}')[0]=="question"
    with pytest.raises(ValueError):
        _userio_core.voice_control_request(b'{"action":[]}')
    with pytest.raises(ValueError):
        _userio_core.voice_control_request(b"{}\n{}\n")
