"""Selected Matrix gap page effect path; all transport is fictional."""
import json
from urllib.parse import urlsplit, parse_qs, unquote
import pytest

from universal_userio.channels.matrix import MatrixReader
from universal_userio.rust_core_binding import CoreBindingError

ROOM = "!fictional:fixture.invalid"
FOREIGN = "!outside:fixture.invalid"
OWN = "@fixture:fixture.invalid"
PEER = "@fictional-peer:fixture.invalid"


def event(number):
    return {"event_id":f"$e{number}", "sender":PEER, "type":"m.room.message",
            "origin_server_ts":1000, "content":{"msgtype":"m.text","body":f"synthetic {number}"}}


def reader(pages, *, reply=None, selected=True):
    http, native = [], []

    class Response:
        def __init__(self, value): self.value=value
        def __enter__(self): return self
        def __exit__(self, *_): return False
        def read(self): return json.dumps(self.value).encode()

    def run(request, timeout):
        path=urlsplit(request.full_url)
        http.append((unquote(path.path),parse_qs(path.query)))
        return Response(pages.pop(0))

    def evaluate(raw):
        request=json.loads(raw)
        operation,data=request["operation"],request["input"]
        native.append((operation,data))
        if operation=="matrix.accept_gap_page":
            result = ({"error":"history_batch_limit"} if data["received_count"]+data["chunk_count"] > data["limit"]
                      else {"complete":data["end_kind"] in {"stop","missing"}}) if reply is None else reply
        else:
            assert operation=="matrix.project_room"
            rows=[{"room_id":data["room_id"],"event_id":item["event_id"],"sender":item["sender"],
                   "body":item["body"],"received_at":1.0,"direction":"incoming"}
                  for item in data["events"]]
            result={"messages":rows,"consumed":len(rows)}
        return json.dumps({"version":1,"request_id":request["request_id"],"ok":True,"result":result}).encode()

    instance=MatrixReader("https://fixture.invalid","fictional-token",(ROOM,),OWN,runner=run,
                          projection_evaluator=evaluate if selected else None)
    return instance,http,native


def sync():
    return {"next_batch":"next-fixture","rooms":{"join":{
        ROOM:{"timeline":{"limited":True,"prev_batch":"secret-start","events":[event(3)]}},
        FOREIGN:{"timeline":{"limited":True,"prev_batch":"foreign-start","events":[event(4)]}}}}}


def test_selected_gap_page_gate_drives_exact_existing_room_and_no_opaque_tokens_cross_abi():
    pages=[{"chunk":[event(2)],"end":"secret-middle"},{"chunk":[],"end":"secret-earlier"},
           {"chunk":[event(1)],"end":"secret-previous"}]
    instance,http,native=reader(pages)
    messages,nxt=instance.poll("secret-previous",limit=4,data=sync())
    assert [m.event_id for m in messages]==["$e1","$e2","$e3"] and nxt=="next-fixture"
    assert [query["from"] for _,query in http]==[["secret-start"],["secret-middle"],["secret-earlier"]]
    assert all(path.endswith("/rooms/"+ROOM+"/messages") and query["to"]==["secret-previous"] for path,query in http)
    gates=[data for op,data in native if op=="matrix.accept_gap_page"]
    assert gates==[
        {"limit":4,"received_count":0,"chunk_count":1,"end_kind":"next"},
        {"limit":4,"received_count":1,"chunk_count":0,"end_kind":"next"},
        {"limit":4,"received_count":1,"chunk_count":1,"end_kind":"stop"},
    ]
    assert "secret-" not in json.dumps(gates) and "fictional-peer" not in json.dumps(gates)
    assert native[-1][0]=="matrix.project_room"


def test_empty_provider_end_is_terminal_legacy_shape_and_rollback():
    for selected in (True,False):
        instance,http,native=reader([{"chunk":[event(1)]}],selected=selected)
        rows,nxt=instance.poll("secret-previous",limit=4,data=sync())
        assert [m.event_id for m in rows]==["$e1","$e3"] and nxt=="next-fixture"
        assert len(http)==1
        if selected:
            assert native[0]==("matrix.accept_gap_page",{"limit":4,"received_count":0,"chunk_count":1,"end_kind":"missing"})
        else:
            assert native==[]


@pytest.mark.parametrize("reply", [{"complete":True}, {"complete":False,"extra":True}, {"complete":0}])
def test_bad_native_result_never_skips_pending_gap_or_returns_new_cursor(reply):
    instance,http,native=reader([{"chunk":[event(2)],"end":"secret-middle"}],reply=reply)
    with pytest.raises(CoreBindingError):
        instance.poll("secret-previous",limit=4,data=sync())
    assert len(http)==1 and [op for op,_ in native]==["matrix.accept_gap_page"]


def test_oversized_raw_chunk_refuses_before_projection_even_with_false_positive():
    page={"chunk":[event(1),None,event(2)],"end":"secret-previous"}
    for answer, expected_error in [(None,RuntimeError),({"complete":True},CoreBindingError)]:
        instance,http,native=reader([page],reply=answer)
        with pytest.raises(expected_error):
            instance.poll("secret-previous",limit=2,data=sync())
        assert len(http)==1 and [op for op,_ in native]==["matrix.accept_gap_page"]


def test_invalid_raw_page_or_repeated_token_never_dispatches_again():
    instance,http,native=reader([{"chunk":"not-a-list","end":"secret-middle"}])
    with pytest.raises(RuntimeError,match="invalid Matrix history page"):
        instance.poll("secret-previous",limit=3,data=sync())
    assert len(http)==1 and native==[]
    instance,http,native=reader([{"chunk":[],"end":"secret-start"}])
    with pytest.raises(RuntimeError,match="catch-up budget"):
        instance.poll("secret-previous",limit=3,data=sync())
    assert len(http)==1 and [op for op,_ in native]==["matrix.accept_gap_page"]
