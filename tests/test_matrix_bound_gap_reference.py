"""Actual legacy MatrixReader limited-timeline fixture; no session or network."""
import ast
from dataclasses import dataclass
import json
from pathlib import Path
from types import SimpleNamespace
from typing import Any
import urllib.parse
import urllib.request
import pytest

ROOT=Path(__file__).resolve().parents[1]
ROOM="!fixture:example.invalid"
FOREIGN="!foreign:example.invalid"
OWN="@fixture:example.invalid"
SENDER="@fictional:example.invalid"
tree=ast.parse((ROOT/"src/universal_userio/channels/matrix.py").read_text())
classes=[node for node in tree.body if isinstance(node,ast.ClassDef) and node.name in {"MatrixReader","MatrixMessage"}]
namespace={"dataclass":dataclass,"Any":Any,"json":json,"urllib":urllib,
           "time":SimpleNamespace(monotonic=lambda:100.0),"_matrix_open":None,
           "__name__":__name__}
exec(compile(ast.Module(body=classes,type_ignores=[]),"matrix-reader","exec"),namespace)
Reader=namespace["MatrixReader"]

def event(i,body, sender=SENDER):
    return {"event_id":i,"sender":sender,"type":"m.room.message","origin_server_ts":1000,
            "content":{"msgtype":"m.text","body":body}}

def make_reader(pages):
    calls=[]
    class Response:
        def __init__(self,p):self.p=p
        def __enter__(self):return self
        def __exit__(self,*args):pass
        def read(self): return json.dumps(self.p).encode()
    def runner(req,timeout):
        url=urllib.parse.urlsplit(req.full_url)
        # Fixture host and room only; no real service or network is consulted.
        calls.append((url.path,urllib.parse.parse_qs(url.query),timeout))
        page=pages.pop(0)
        if isinstance(page,Exception): raise page
        return Response(page)
    reader=Reader("https://fixture.invalid","fictional",(ROOM,),OWN,runner=runner)
    return reader,calls

def test_gap_order_empty_page_continuation_scope_and_marker():
    reader,calls=make_reader([{"chunk":[event("$2","two")],"end":"middle"},
        {"chunk":[],"end":"first"},{"chunk":[event("$1","one")],"end":"previous"}])
    data={"next_batch":"next-fixture","rooms":{"join":{
        ROOM:{"timeline":{"limited":True,"prev_batch":"start","events":[event("$3","three")]}},
        FOREIGN:{"timeline":{"limited":True,"prev_batch":"foreign","events":[]}}}}}
    got,nxt=reader.poll("previous",limit=4,data=data)
    assert [m.body for m in got]==["one","two","three"] and nxt=="next-fixture"
    assert len(calls)==3
    assert [query["from"] for _,query,_ in calls]==[["start"],["middle"],["first"]]
    for path,query,timeout in calls:
        assert urllib.parse.unquote(path).endswith("/rooms/"+ROOM+"/messages")
        assert query["to"]==["previous"] and query["dir"]==["b"] and query["limit"]==["4"]
        assert json.loads(query["filter"][0])=={"types":["m.room.message"]}
        assert timeout==10

@pytest.mark.parametrize("pages,match,calls_expected", [
    ([{"chunk":[],"end":"start"}],"catch-up budget",1),
    ([{"chunk":"not-list"}],"invalid Matrix history page",1),
    ([{"chunk":[event("$1","one"),event("$2","two")]}],"history batch exceeds limit",1),
    ([RuntimeError("fixture offline")],"fixture offline",1),
])
def test_gap_errors_no_retry_or_partial_result(pages,match,calls_expected):
    reader,calls=make_reader(pages)
    with pytest.raises(RuntimeError,match=match):
        reader._gap(ROOM,"start","previous",1,{"calls":0,"deadline":145.0})
    assert len(calls)==calls_expected

def test_gap_refuses_missing_start_or_exhausted_budget_before_request():
    reader,calls=make_reader([])
    with pytest.raises(RuntimeError,match="no history token"):
        reader._gap(ROOM,None,"previous",4,{"calls":0,"deadline":145.0})
    with pytest.raises(RuntimeError,match="catch-up budget"):
        reader._gap(ROOM,"start","previous",4,{"calls":64,"deadline":145.0})
    with pytest.raises(RuntimeError,match="catch-up budget"):
        reader._gap(ROOM,"start","previous",4,{"calls":0,"deadline":99.0})
    assert calls==[]
