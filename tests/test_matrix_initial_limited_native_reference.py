"""Actual Matrix legacy limited initial timeline versus bounded later gap."""
import io,json
from pathlib import Path
from urllib.parse import urlsplit,parse_qs
import pytest
from universal_userio.channels.matrix import MatrixReader
ROOT=Path(__file__).resolve().parents[1]
def event(id,body):
    return {"type":"m.room.message","event_id":id,"sender":"@sender:fixture.invalid","origin_server_ts":1000,"content":{"msgtype":"m.text","body":body}}

def test_actual_matrix_limited_initial_does_not_gap_but_later_does():
    calls=[]
    def runner(request,*,timeout):
        calls.append(request.full_url)
        query=parse_qs(urlsplit(request.full_url).query)
        assert query["from"]==["history"] and query["to"]==["prior"] and query["dir"]==["b"]
        return io.BytesIO(json.dumps({"chunk":[event("$old","older")],"end":"prior"}).encode())
    reader=MatrixReader("https://fixture.invalid","fictional-token",("*",),"@owner:fixture.invalid",runner=runner,include_own=True)
    data={"next_batch":"next","rooms":{"join":{"!room:fixture.invalid":{"timeline":{"limited":True,"events":[event("$new","recent")]}}}}}
    # Connected worker passes cursor or "", including durable absent cursor.
    rows,next_batch=reader.poll("",limit=1000,data=data)
    assert [(r.event_id,r.body) for r in rows]==[("$new","recent")] and next_batch=="next" and calls==[]
    with pytest.raises(RuntimeError,match="no history token"):
        reader.poll("prior",limit=1000,data=data)
    assert calls==[]
    data["rooms"]["join"]["!room:fixture.invalid"]["timeline"]["prev_batch"]="history"
    rows,next_batch=reader.poll("prior",limit=1000,data=data)
    assert [(r.event_id,r.body) for r in rows]==[("$old","older"),("$new","recent")] and next_batch=="next" and len(calls)==1
    source=(ROOT/"rust/userio-read-store/src/configured_matrix_poll_page.rs").read_text()
    assert "if room.limited && !prior.is_empty()" in source
