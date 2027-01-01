"""Fictional actual legacy Matrix room order/gap budget; no network."""
import ast, json, urllib.parse, urllib.request
from pathlib import Path
from types import SimpleNamespace
ROOT=Path(__file__).resolve().parents[1]
def legacy_reader(trace):
    tree=ast.parse((ROOT/"src/universal_userio/channels/matrix.py").read_text())
    cls=next(n for n in ast.walk(tree) if isinstance(n,ast.ClassDef) and n.name=="MatrixReader")
    funcs=[n for n in cls.body if isinstance(n,ast.FunctionDef) and n.name in ("poll","_gap")]
    ns={"json":json,"time":SimpleNamespace(monotonic=lambda:0.0),"urllib":SimpleNamespace(parse=urllib.parse,request=urllib.request),
        "MatrixMessage":lambda room_id,event_id,sender,body,received_at,direction:SimpleNamespace(room_id=room_id,event_id=event_id,sender=sender)}
    exec(compile(ast.Module(body=funcs,type_ignores=[]),"<legacy matrix poll>","exec"),ns)
    def runner(req,timeout):
        trace.append((urllib.parse.urlsplit(req.full_url).path,urllib.parse.parse_qs(urllib.parse.urlsplit(req.full_url).query),timeout))
        return SimpleNamespace() # replaced below by exact fake context response
    class Reply:
        def __enter__(self):return self
        def __exit__(self,*args):return False
        def read(self):return json.dumps({"chunk":[event("$old")],"end":"prior"}).encode()
    def fake(req,timeout):runner(req,timeout);return Reply()
    reader=SimpleNamespace(homeserver="https://fixture.invalid",token="fictional-token",room_ids={"*"},own_user_id="@own:fixture.invalid",include_own=True,projection_evaluator=None,runner=fake)
    reader._gap=lambda *args:ns["_gap"](reader,*args)
    return reader,ns["poll"]
def event(id):
    return {"event_id":id,"sender":"@other:fixture.invalid","type":"m.room.message","origin_server_ts":1000,"content":{"msgtype":"m.text","body":"fictional"}}
def test_actual_legacy_order_shared_gap_limit_and_retained_source():
    trace=[];reader,poll=legacy_reader(trace)
    data={"next_batch":"next","rooms":{"join":{
        "!ordinary:fixture.invalid":{"timeline":{"events":[event("$first")]}},
        "!limited:fixture.invalid":{"timeline":{"limited":True,"prev_batch":"history","events":[event("$new")]}}
    }}}
    rows,next_batch=poll(reader,"prior",limit=5,data=data)
    assert [r.event_id for r in rows]==["$first","$old","$new"] and next_batch=="next"
    assert len(trace)==1 and trace[0][1]=={"from":["history"],"to":["prior"],"dir":["b"],"limit":["4"],"filter":['{"types":["m.room.message"]}']}
    source=(ROOT/"rust/userio-read-store/src/configured_matrix_poll_page.rs").read_text()
    assert "read_bound_room_gap" in source and "shared_calls" in source
    assert "consumed" in source and "ProjectedMatrixPollPage" in source
    assert "ExistingRoomGap" in source and "Pinned" in source
def test_actual_legacy_missing_history_refuses_no_gap_request():
    trace=[];reader,poll=legacy_reader(trace)
    data={"next_batch":"next","rooms":{"join":{"!limited:fixture.invalid":{"timeline":{"limited":True,"events":[event("$new")]}}}}}
    try:poll(reader,"prior",limit=5,data=data)
    except RuntimeError as error:assert "no history token" in str(error)
    else:raise AssertionError("missing gap token accepted")
    assert trace==[]
    source=(ROOT/"rust/userio-read-store/src/configured_matrix_poll_page.rs").read_text()
    assert "prev_batch" in source and "remaining_limit" in source
    # Projection cannot advance a cursor. The receipt-owned consumer
    # stages rows and cursor together and proves the committed readback.
    assert "set_cursor(" not in source
    consumer=(ROOT/"rust/userio-read-store/src/configured_matrix_poll_ingress.rs").read_text()
    assert "stage_complete_text_page(" in consumer and "SelectedPageCursor::Matrix" in consumer
    assert "DurableTextPageReceipt" in consumer and ".verify_committed(" in consumer
    assert "recheck_expected_cursor(expected)" in consumer
