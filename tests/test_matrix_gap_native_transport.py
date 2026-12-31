"""Actual Matrix limited timeline catch-up uses one bound native traversal."""
import json
import pytest
import universal_userio.rust_core_binding as binding
import universal_userio.channels.matrix as matrix
from universal_userio.matrix_ingress import poll_once

ROOM="!fixture:host"
BASE="https://fixture.invalid/matrix"
ACCOUNT="matrix"
def event(eid):
    return {"type":"m.room.message","sender":"@peer:host","event_id":eid,"origin_server_ts":1500,
            "content":{"msgtype":"m.text","body":"fictional"}}
def timeline(room=ROOM):
    return {"room_id":room,"limited":True,"prev_batch":"older","events":[event("$new")]}
SYNC={"next_batch":"next","timelines":[timeline()]}

def evaluate(raw):
    req=json.loads(raw)
    assert req["operation"]=="matrix.project_room"
    data=req["input"]
    rows=[{"room_id":data["room_id"],"event_id":row["event_id"],"sender":row["sender"],
           "body":row["body"],"received_at":1.5,"direction":"incoming"} for row in data["events"]]
    return json.dumps({"version":1,"request_id":req["request_id"],"ok":True,
                       "result":{"messages":rows,"consumed":len(rows)}}).encode()

class Sink:
    def __init__(self):self.rows=[];self.cursors=[]
    def cursor(self,key):return "prior"
    def send_message(self,**row):self.rows.append(row)
    def set_cursor(self,key,value):self.cursors.append((key,value))

def configured(monkeypatch,reader,sync=SYNC):
    def no_network(*a,**k):pytest.fail("Python gap HTTP effect called")
    monkeypatch.setattr(matrix,"_matrix_open",no_network)
    monkeypatch.setattr(binding,"native_matrix_sync_reader_for",lambda selected:lambda *a:sync)
    monkeypatch.setattr(binding,"native_matrix_gap_reader_for",lambda selected:reader,raising=False)
    instance=matrix.MatrixReader(BASE,"synthetic",(ROOM,),"@self:host",runner=no_network,
                                 projection_evaluator=evaluate)
    instance.account_ref=ACCOUNT
    return instance

def test_actual_native_sync_gap_keeps_exact_scope_and_order(monkeypatch):
    calls=[]
    def read(base,token,account,rooms,own,include_own,room,start,stop,limit,prior_calls,remaining):
        calls.append((base,token,account,rooms,own,include_own,room,start,stop,limit,prior_calls))
        assert 0<remaining<=45
        return {"room_id":room,"stop":stop,"events":[event("$older"),event("$old")],"calls":2}
    sink=Sink()
    assert poll_once(sink,configured(monkeypatch,read),limit=10)==3
    assert calls==[(BASE,"synthetic",ACCOUNT,[ROOM],"@self:host",False,ROOM,"older","prior",10,0)]
    assert [row["message_id"] for row in sink.rows]==[ROOM+":$older",ROOM+":$old",ROOM+":$new"]
    assert sink.cursors==[("matrix","next")]

@pytest.mark.parametrize("answer",[
    RuntimeError("opaque"),None,{"room_id":"foreign","stop":"prior","events":[],"calls":1},
    {"room_id":ROOM,"stop":"other","events":[],"calls":1},
    {"room_id":ROOM,"stop":"prior","events":[],"calls":65},
    {"room_id":ROOM,"stop":"prior","events":[event("$x")]*11,"calls":1},
])
def test_bad_native_complete_gap_never_imports_or_advances(monkeypatch,answer):
    calls=[]
    def read(*scope):
        calls.append(scope)
        if isinstance(answer,Exception):raise answer
        return answer
    sink=Sink()
    with pytest.raises(RuntimeError):poll_once(sink,configured(monkeypatch,read),limit=10)
    assert len(calls)==1 and not sink.rows and not sink.cursors

def test_shared_native_call_budget_is_not_reset_between_rooms(monkeypatch):
    room2="!second:host"
    sync={"next_batch":"next","timelines":[timeline(),timeline(room2)]}
    calls=[]
    def read(*scope):
        room=scope[6];stop=scope[8];prior_calls=scope[10]
        calls.append(prior_calls)
        return {"room_id":room,"stop":stop,"events":[],"calls":prior_calls+2}
    instance=configured(monkeypatch,read,sync)
    instance.room_ids=frozenset({ROOM,room2})
    assert poll_once(Sink(),instance)==2
    assert calls==[0,2]
