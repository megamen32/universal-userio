"""Selected MAX sender lookup planning; fictional provider and sink only."""
import json
import pytest

from universal_userio import max_ingress


class Client:
    profile={"profile":{"contact":{"id":77,"names":[{"name":"fictional own name"}]}}}
    def __init__(self):self.calls=[]
    def contacts(self,ids):
        self.calls.append(ids)
        return [{"id":i,"names":[{"name":f"fictional {i}"}],"username":f"user{i}"} for i in ids]


def evaluator(calls, override=None):
    def evaluate(raw):
        request=json.loads(raw)
        operation,data=request["operation"],request["input"]
        calls.append((operation,data))
        assert operation=="max.plan_group_sender_lookup"
        ids=sorted({item["sender_id"] for item in data["senders"]
                    if not item["cached"] and item["retry_at"]<=data["now"]})
        result={"batches":[ids[i:i+100] for i in range(0,len(ids),100)]} if override is None else override
        return json.dumps({"version":1,"request_id":request["request_id"],"ok":True,"result":result}).encode()
    return evaluate


def test_actual_selected_sender_lookup_batches_only_observed_uncached_due_ids(monkeypatch):
    monkeypatch.setattr(max_ingress.time,"monotonic",lambda:10.0)
    client=Client();calls=[];cache={"3":"fictional previous cache"};retry={"4":11.0,"5":10.0}
    rows=[{"sender":x,"text":"fictional body"} for x in [9,1,77,3,4,5,9,"not numeric",None]]
    max_ingress.group_sender_names(client,rows,cache,retry,evaluator=evaluator(calls))
    assert client.calls==[[1,5,9]]
    assert cache["1"]=="fictional 1 · @user1" and cache["77"]=="fictional own name"
    assert retry=={"4":11.0}
    payload=calls[0][1]
    assert set(payload)=={"now","senders"} and payload["now"]==10.0
    assert {row["sender_id"] for row in payload["senders"]}=={"1","3","4","5","9","77"}
    assert all(set(row)=={"sender_id","cached","retry_at"} for row in payload["senders"])
    assert "fictional" not in json.dumps(payload)
    max_ingress.group_sender_names(client,rows,cache,retry,evaluator=evaluator(calls))
    assert client.calls==[[1,5,9]]


def test_selected_batches_have_exact_legacy_lexical_order_and_cap(monkeypatch):
    monkeypatch.setattr(max_ingress.time,"monotonic",lambda:0.0)
    rows=[{"sender":i} for i in reversed(range(205))]
    selected=Client();legacy=Client();calls=[]
    selected_cache={};legacy_cache={}
    max_ingress.group_sender_names(selected,rows,selected_cache,evaluator=evaluator(calls))
    max_ingress.group_sender_names(legacy,rows,legacy_cache)
    assert selected.calls==legacy.calls
    assert [len(batch) for batch in selected.calls]==[100,100,4] # self already known
    assert selected_cache==legacy_cache


def test_selected_partial_contact_results_retry_after_30_seconds_without_replay(monkeypatch):
    now=[10.0];monkeypatch.setattr(max_ingress.time,"monotonic",lambda:now[0])
    calls=[];cache={};retry={}
    class Partial(Client):
        def contacts(self,ids):
            self.calls.append(ids)
            return [] if len(self.calls)==1 else [{"id":1,"names":[{"name":"fictional recovered"}]}]
    client=Partial()
    for _ in range(2):
        max_ingress.group_sender_names(client,[{"sender":1}],cache,retry,evaluator=evaluator(calls))
    assert client.calls==[[1]] and retry=={"1":40.0}
    now[0]=40.0
    max_ingress.group_sender_names(client,[{"sender":1}],cache,retry,evaluator=evaluator(calls))
    assert client.calls==[[1],[1]] and cache["1"]=="fictional recovered" and retry=={}


@pytest.mark.parametrize("plan", [
    {"batches":[["1","999"]]}, {"batches":[["1","1"]]}, {"batches":[["2","1"]]},
    {"batches":[["1"]]}, {"batches":[["1"],["2"]]}, {"batches":[[1,"2"]]},
    {"batches":[["1","2"]],"unexpected":True}, {"batches":[[]]}, {"batches":[]},
])
def test_bad_native_plan_never_looks_up_any_contact_or_updates_retry(monkeypatch,plan):
    monkeypatch.setattr(max_ingress.time,"monotonic",lambda:10.0)
    client=Client();calls=[];cache={};retry={}
    max_ingress.group_sender_names(client,[{"sender":1},{"sender":2}],cache,retry,evaluator=evaluator(calls,plan))
    assert client.calls==[] and retry=={} and set(cache)=={"77"}
    assert len(calls)==1


def test_real_group_backfill_passes_selected_evaluator_and_does_not_discard_body(monkeypatch):
    monkeypatch.setattr(max_ingress.time,"monotonic",lambda:10.0)
    monkeypatch.setattr(max_ingress,"chat_catalog",lambda _:([{"id":100,"type":"GROUP"}],{}))
    class History(Client):
        def history(self,chat_id,backward):
            assert (chat_id,backward)==("100",30)
            return [{"id":1,"sender":5,"time":1000,"text":"fictional body"}]
    class Sink:
        def __init__(self):self.messages=[]
        def send_max_message(self,**kwargs):self.messages.append(kwargs)
    calls=[];client=History();sink=Sink()
    assert max_ingress.backfill(sink,client,attachment_evaluator=evaluator(calls))==1
    assert client.calls==[[5]]
    assert sink.messages[0]["envelope"]["sender_name"]=="fictional 5 · @user5"
    assert sink.messages[0]["envelope"]["body"]=="fictional body"
    calls=[];client=History();sink=Sink()
    assert max_ingress.backfill(sink,client,attachment_evaluator=evaluator(calls,{"batches":[["999"]]}))==1
    assert client.calls==[]
    assert sink.messages[0]["envelope"]["sender_name"]==""
    assert sink.messages[0]["envelope"]["body"]=="fictional body"

@pytest.mark.parametrize("sender", ["٢", "18446744073709551616", "1"*21])
def test_outside_ordinary_provider_id_shape_does_not_dispatch_or_fallback(monkeypatch, sender):
    monkeypatch.setattr(max_ingress.time,"monotonic",lambda:10.0)
    client=Client();calls=[];cache={};retry={}
    max_ingress.group_sender_names(client,[{"sender":sender}],cache,retry,evaluator=evaluator(calls))
    assert client.calls==[] and retry=={} and calls==[]
