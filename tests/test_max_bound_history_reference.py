"""Existing MAX history methods with a fake already-bound client only.
No session, network, protocol opcode, credential or real provider is used.
"""
import ast
import asyncio
from pathlib import Path
from types import SimpleNamespace
from typing import Any
import pytest
from universal_userio.channels.max import MaxChannel
from userio_adapter_sdk import stable_ref_id

SOURCE = Path(__file__).resolve().parents[1]/"src/universal_userio/channels/max_client.py"
# Execute exactly the ordinary history method, not MaxClient initialization.
# Opaque read operation represented by a fictional sentinel, never a wire code.
sentinel = object()
CLOCK = 1700000000.125
method = next(node for node in ast.walk(ast.parse(SOURCE.read_text()))
              if isinstance(node, ast.FunctionDef) and node.name=="history")
ns={"Any":Any,"OP_GET_HISTORY":sentinel,"time":SimpleNamespace(time=lambda:CLOCK)}
exec(compile(ast.Module(body=[method],type_ignores=[]),"history","exec"),ns)

class FakeBoundClient:
    history=ns["history"]
    profile={"profile":{"contact":{"id":"fixture-self"}}}
    def __init__(self,payload):
        self.payload=payload
        self.calls=[]
    def _roundtrip(self,operation,payload):
        assert operation is sentinel
        self.calls.append(payload)
        if isinstance(self.payload,Exception):
            raise self.payload
        return self.payload

ROWS=[{"id":"a","text":"first","sender":"fixture-self","time":-1},
      {"id":"b","text":"second","sender":"fixture-other","time":0},
      {"id":"c","text":"third"}]

@pytest.mark.parametrize("limit,backward,count",[(None,100,3),(0,100,3),(-1,1,2),(1,1,1),(999,100,3)])
def test_existing_sdk_history_one_read_clamp_and_order(limit,backward,count):
    client=FakeBoundClient({"messages":ROWS})
    got=asyncio.run(MaxChannel(client).read_chat("42",limit))
    assert len(got)==count and got[0].id==stable_ref_id("a") and got[0].out is True
    assert got[0].date.isoformat()=="1969-12-31T23:59:59.999000+00:00"
    # Opaque current marker belongs to the existing bound client, not the
    # native outer adapter; the fixture alone supplies its clock.
    assert client.calls==[{"chatId":42,"from":int(CLOCK*1000),"backward":backward,"forward":0}]

@pytest.mark.parametrize("payload",[None,{},{"messages":None},{"messages":"wrong"},[]])
def test_existing_payload_missing_or_nonlist_messages_returns_empty(payload):
    client=FakeBoundClient(payload)
    assert asyncio.run(MaxChannel(client).read_chat("42"))==[]
    assert len(client.calls)==1

def test_exact_read_only_projects_first_match_and_absent():
    client=FakeBoundClient({"messages":[{"id":"ignored","time":"invalid"},
        {"id":"b","text":"first match"},{"id":"b","time":"invalid"}]})
    found=asyncio.run(MaxChannel(client).read_message("42",stable_ref_id("b")))
    assert found.text=="first match"
    assert asyncio.run(MaxChannel(client).read_message("42",stable_ref_id("absent"))) is None
    assert len(client.calls)==2

def test_existing_errors_no_retry_and_all_matching_rows_before_slice():
    client=FakeBoundClient(RuntimeError("fixture offline"))
    with pytest.raises(RuntimeError,match="fixture offline"):
        asyncio.run(MaxChannel(client).read_chat("42"))
    assert len(client.calls)==1
    client=FakeBoundClient({"messages":[{"id":"a"},{"id":"b","time":"invalid"}]})
    with pytest.raises(ValueError):
        asyncio.run(MaxChannel(client).read_chat("42",1))
    assert len(client.calls)==1
    client=FakeBoundClient("truthy invalid")
    with pytest.raises(AttributeError):
        asyncio.run(MaxChannel(client).read_chat("42"))
    assert len(client.calls)==1

def test_actual_max_messenger_history_page_reference():
    import json
    from pathlib import Path
    from types import SimpleNamespace
    from universal_userio.messenger_max import MaxMessengerProvider
    root=Path(__file__).resolve().parents[1]
    fixture=json.loads((root/"rust/userio-max-adapter/tests/fixtures/max_messenger_history_page.json").read_text())
    for case in fixture["cases"]:
        class Client:
            profile={"profile":{"contact":{"id":"fixture-self"}}}
            def __init__(self):self.calls=[]
            def history(self,peer,*,backward,before):
                self.calls.append([peer,backward,before])
                pairs=case.get("pairs")
                if pairs is None:
                    pairs=[(f"fixture-{i}",1000+i) for i in range(case["generated_count"])]
                return [{"id":ident,"time":stamp,"text":"fixture","sender":"fixture-self"} for ident,stamp in pairs]
        client=Client()
        p=MaxMessengerProvider(SimpleNamespace(max_client=client,max_user_id="fixture-owner"))
        scope=case["scope"]
        p.account_ref=scope["account_ref"]
        call=lambda:p.history(peer_id=scope["peer_id"],conversation_id=scope["conversation_id"],
                              limit=case["limit"],cursor=case["cursor"])
        if not case["valid"]:
            with pytest.raises(ValueError):call()
            assert not client.calls
            continue
        page=call()
        assert client.calls==[case["expected"]["request"]]
        assert [m["source"]["provider_message_id"] for m in page["messages"]]==case["expected"]["ids"]
        assert page["next_cursor"]==case["expected"]["next_cursor"]
        assert page["page_limit"]==case["expected"]["page_limit"] and page["partial"] and not page["more_stored"]

def test_actual_max_messenger_history_canonical_projection():
    import json
    from types import SimpleNamespace
    from universal_userio.messenger_max import MaxMessengerProvider
    root=Path(__file__).resolve().parents[1]
    fixtures=root/"rust/userio-max-adapter/tests/fixtures"
    cases=json.loads((fixtures/"max_messenger_history_projection.json").read_text())["cases"]
    cases+=json.loads((fixtures/"max_messenger_history_projection_refusals.json").read_text())["cases"]
    for case in cases:
        class Client:
            profile={"profile":{"contact":{"id":"fixture-self"}}}
            def __init__(self):self.calls=[]
            def history(self,peer,*,backward,before):
                self.calls.append([peer,backward,before])
                return case["rows"]
        client=Client()
        p=MaxMessengerProvider(SimpleNamespace(max_client=client,max_user_id="fixture-owner"))
        scope=case["scope"]
        p.account_ref=scope["account_ref"]
        call=lambda:p.history(peer_id=scope["peer_id"],conversation_id=scope["conversation_id"],limit=case["limit"])
        if case["legacy_valid"]:
            assert call()==case["expected"],case["name"]
        else:
            with pytest.raises(ValueError):call()
        assert client.calls==[case["request"]]
