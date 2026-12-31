"""Actual Matrix poll workers use fixed native sync under existing scope."""
import json
from types import SimpleNamespace
import pytest
import universal_userio.rust_core_binding as binding
import universal_userio.channels.matrix as matrix
import universal_userio.account_connections as connections
from universal_userio.matrix_ingress import poll_once

USER, ACCOUNT, ROOM = "fixture-user","matrix:fixture-account","!fixture:host"
EVENT={"type":"m.room.message","sender":"@peer:host","event_id":"$fixture","origin_server_ts":1500,
       "content":{"msgtype":"m.text","body":"fictional"}}
TIMELINE={"room_id":ROOM,"limited":False,"prev_batch":None,"events":[EVENT]}
SYNC={"next_batch":"next","timelines":[TIMELINE]}
REG={"id":ACCOUNT,"provider":"matrix","enabled":True,"capabilities":["read"],"credential_ref":"connector:fixture"}
JOB={**REG,"user_id":USER}
SECRET={"account_id":ACCOUNT,"user_id":USER,"homeserver":"https://fixture.invalid/matrix",
        "access_token":"synthetic","matrix_user_id":"@self:host"}

def evaluator(raw):
    req=json.loads(raw)
    assert req["operation"]=="matrix.project_room"
    data=req["input"]
    rows=[{"room_id":data["room_id"],"event_id":row["event_id"],"sender":row["sender"],
        "body":row["body"],"received_at":1.5,"direction":"incoming"} for row in data["events"]]
    return json.dumps({"version":1,"request_id":req["request_id"],"ok":True,
                       "result":{"messages":rows,"consumed":len(rows)}}).encode()

def selected(monkeypatch,reader):
    def no_network(*a,**k):pytest.fail("Python HTTP effect called")
    monkeypatch.setattr(matrix,"_matrix_open",no_network)
    monkeypatch.setattr(binding,"native_matrix_sync_reader_for",
                        lambda selected:reader if selected is evaluator else None,raising=False)
    return no_network

class Sink:
    def __init__(self,cursor="prior",fail=False):
        self.prior=cursor
        self.fail=fail
        self.messages=[]
        self.cursors=[]
    def cursor(self,key):return self.prior
    def send_message(self,**row):
        if self.fail:raise RuntimeError("sink unavailable")
        self.messages.append(row)
    def set_cursor(self,key,value):self.cursors.append((key,value))

def test_actual_scoped_standalone_poll_keeps_cursor_after_delivery(monkeypatch):
    calls=[]
    def read(base,token,rooms,cursor):
        calls.append((base,token,rooms,cursor))
        return SYNC
    runner=selected(monkeypatch,read)
    reader=matrix.MatrixReader(SECRET["homeserver"],SECRET["access_token"],(ROOM,),
        SECRET["matrix_user_id"],runner=runner,projection_evaluator=evaluator)
    sink=Sink()
    assert poll_once(sink,reader)==1
    assert calls==[(SECRET["homeserver"],"synthetic",[ROOM],"prior")]
    assert sink.messages[0]["message_id"]==ROOM+":$fixture"
    assert sink.cursors==[("matrix","next")]

def test_foreign_malformed_or_failed_native_sync_never_advances_cursor(monkeypatch):
    for value in ({**SYNC,"timelines":[{**TIMELINE,"room_id":"foreign"}]},
                  {**SYNC,"timelines":[TIMELINE,TIMELINE]},
                  {**SYNC,"next_batch":"x"*(64*1024+1)},None,RuntimeError("opaque")):
        def read(*scope):
            if isinstance(value,Exception):raise value
            return value
        runner=selected(monkeypatch,read)
        reader=matrix.MatrixReader(SECRET["homeserver"],"synthetic",(ROOM,),"@self:host",
                                  runner=runner,projection_evaluator=evaluator)
        sink=Sink()
        with pytest.raises(RuntimeError):poll_once(sink,reader)
        assert not sink.messages and not sink.cursors

def test_registered_connected_worker_same_vault_scope_and_refusals(monkeypatch):
    reads=[]
    def read(*scope):
        reads.append(scope)
        return SYNC
    runner=selected(monkeypatch,read)
    # The worker's actual MatrixReader default effect is replaced only for the
    # fixture; there is no provider request or credential file access.
    monkeypatch.setattr(connections,"MatrixReader",
        lambda *args,**kw: matrix.MatrixReader(*args,runner=runner,**kw))
    monkeypatch.setattr("universal_userio.matrix_crypto.enabled_for",lambda account:False)
    for registration,secret,allowed in [(REG,SECRET,True),({**REG,"capabilities":[]},SECRET,False),
                                          (REG,{**SECRET,"account_id":"other"},False)]:
        received,cursors,vault_reads=[],[],[]
        store=SimpleNamespace(_core_read_evaluator=evaluator,
            accounts=lambda *,user_id:[registration],
            user_preference=lambda key,*,user_id:"prior",
            set_user_preference=lambda key,value,*,user_id:cursors.append((key,value,user_id)))
        service=SimpleNamespace(_store=store,receive=lambda message,**scope:received.append((message,scope)))
        def load(reference,**scope):
            vault_reads.append((reference,scope))
            return secret
        worker=connections.UserAccountPoller(service,vault=SimpleNamespace(load=load))
        start=len(reads);worker.poll_registered(JOB)
        if allowed:
            assert reads[start:]==[(SECRET["homeserver"],"synthetic",["*"],"prior")]
            assert len(received)==1 and received[0][1]["user_id"]==USER
            assert received[0][1]["account_ref"]==ACCOUNT
            assert cursors==[("source_cursor:"+ACCOUNT,"next",USER)]
        else:
            assert len(reads)==start and not received and not cursors
            if registration["capabilities"]==[]:assert not vault_reads

def test_explicit_injected_python_runner_and_crypto_data_unchanged(monkeypatch):
    native_calls=[]
    selected(monkeypatch,lambda *scope:native_calls.append(scope))
    class Response:
        def __enter__(self):return self
        def __exit__(self,*args):return None
        def read(self):return json.dumps({"next_batch":"next","rooms":{"join":{ROOM:{"timeline":{"events":[EVENT]}}}}}).encode()
    calls=[]
    def legacy(req,timeout):
        calls.append((req.full_url,timeout))
        return Response()
    reader=matrix.MatrixReader(SECRET["homeserver"],"synthetic",(ROOM,),"@self:host",
                              runner=legacy,projection_evaluator=evaluator)
    assert poll_once(Sink(),reader)==1
    assert calls==[(SECRET["homeserver"]+"/_matrix/client/v3/sync?timeout=0&since=prior",30)]
    assert not native_calls
    assert reader.poll("prior",data={"next_batch":"next","rooms":{"join":{ROOM:{"timeline":{"events":[EVENT]}}}}})[1]=="next"
    assert len(calls)==1 and not native_calls
