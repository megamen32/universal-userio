"""Synthetic incoming-call claim and shutdown lifecycle; never call a provider."""
import concurrent.futures
import os
import stat
import threading
import time

import pytest

from universal_userio import matrix_inbound_calls as module

OWN="@callee:matrix.invalid"
CALLER="@caller:matrix.invalid"
ROOM="!fixture:matrix.invalid"
ACCOUNT={"user_id":"fixture-owner","id":"matrix:fixture","provider":"matrix",
         "credential_ref":"connector:synthetic"}


def call(event="ring-1", *, expired=False):
    return module.InboundMatrixCall(
        room_id=ROOM,event_id="$"+event,caller=CALLER,call_id=event,
        focus={"type":"livekit","livekit_service_url":"https://rtc.invalid/sfu"},
        expires_ms=1000 if expired else 240000,
        origin_server_ts=int(time.time()*1000)-(5000 if expired else 0),
        joined=(OWN,CALLER),membership_id=event)


def verified(request):
    return {"type":"receipt","state":"answered","text":"synthetic greeting",
            "callId":request["call"]["engine_call_id"],"turns":1,
            "cleanup_acknowledged":True,"local_speech_acknowledged":True}


def make_worker(root,monkeypatch,calls,answers,*,after_poll=None):
    seen=[]
    class Vault:
        def load(self,*args,**kwargs):
            return {"homeserver":"https://matrix.invalid","access_token":"synthetic",
                    "matrix_user_id":OWN,"device_id":"synthetic"}
    class Reader:
        def poll(self,cursor):
            if after_poll:after_poll()
            return calls,"synthetic-cursor"
    worker=module.MatrixInboundCallWorker(
        None,allowed_accounts=(OWN,),rtc_auth_url="https://rtc.invalid/sfu",
        call_root=root,reader_factory=lambda *a:Reader(),answers=answers,vault=Vault())
    worker._accounts=lambda:[ACCOUNT]
    worker._project_verified_history=lambda record,**kw:seen.append(record)
    monkeypatch.setattr(module,"configured_read_evaluator",lambda:None,raising=False)
    return worker,seen


def test_atomic_claim_never_replaces_existing_receipt(tmp_path):
    root=tmp_path/"calls"
    identity=call().receipt_id(ACCOUNT["id"])
    barrier=threading.Barrier(2)
    def attempt(who):
        barrier.wait(timeout=5)
        try:
            module.claim_receipt(root,identity,{"call_id":identity,"claimant":who})
            return "won",who
        except FileExistsError:
            return "lost",who
    with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
        results=list(pool.map(attempt,("one","two")))
    assert sorted(result for result,_ in results)==["lost","won"]
    winner=next(who for result,who in results if result=="won")
    assert module.load_receipt(root,identity)["claimant"]==winner
    assert stat.S_IMODE(module.receipt_path(root,identity).stat().st_mode)==0o600


def test_two_workers_observing_no_receipt_cannot_both_answer(tmp_path,monkeypatch):
    root=tmp_path/"calls";ring=call();sent=[]
    original=module.load_receipt
    barrier=threading.Barrier(2)
    def both_observe_missing(root,identity):
        receipt=original(root,identity)
        if receipt is None:barrier.wait(timeout=5)
        return receipt
    monkeypatch.setattr(module,"load_receipt",both_observe_missing)
    lock=threading.Lock()
    def answer(request):
        with lock:sent.append(request["call"]["engine_call_id"])
        return verified(request)
    one,_=make_worker(root,monkeypatch,[ring],answer)
    two,_=make_worker(root,monkeypatch,[ring],answer)
    with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
        outcomes=list(pool.map(lambda worker:worker.poll_once(),(one,two)))
    assert sum(outcomes)==1 and len(sent)==1
    assert original(root,ring.receipt_id(ACCOUNT["id"]))["status"]=="sent"


def test_corrupt_existing_claim_is_preserved_and_next_distinct_call_still_runs(tmp_path,monkeypatch):
    root=tmp_path/"calls";old=call("old");new=call("new")
    path=module.receipt_path(root,old.receipt_id(ACCOUNT["id"]))
    path.parent.mkdir(parents=True)
    path.write_bytes(b"synthetic unreadable existing receipt")
    sent=[]
    def answer(request):
        sent.append(request["call"]["engine_call_id"])
        return verified(request)
    worker,_=make_worker(root,monkeypatch,[old,new],answer)
    assert worker.poll_once()==1 and len(sent)==1
    assert path.read_bytes()==b"synthetic unreadable existing receipt"
    assert module.load_receipt(root,new.receipt_id(ACCOUNT["id"]))["status"]=="sent"


def test_shutdown_while_polling_never_claims_or_answers_returned_calls(tmp_path,monkeypatch):
    root=tmp_path/"calls";ring=call()
    worker,_=make_worker(root,monkeypatch,[ring],lambda *a:pytest.fail("answered after shutdown"),
                         after_poll=lambda:worker.stop.set())
    assert worker.poll_once()==0
    assert not module.receipt_path(root,ring.receipt_id(ACCOUNT["id"])).exists()


def test_shutdown_after_first_answer_keeps_receipt_but_never_answers_next(tmp_path,monkeypatch):
    root=tmp_path/"calls";one=call("one");two=call("two");sent=[]
    def answer(request):
        sent.append(request["call"]["engine_call_id"])
        worker.stop.set()
        return verified(request)
    worker,_=make_worker(root,monkeypatch,[one,two],answer)
    assert worker.poll_once()==1 and len(sent)==1
    assert module.load_receipt(root,one.receipt_id(ACCOUNT["id"]))["status"]=="sent"
    assert not module.receipt_path(root,two.receipt_id(ACCOUNT["id"])).exists()


def test_shutdown_during_durable_claim_never_dispatches_or_replays(tmp_path,monkeypatch):
    root=tmp_path/"calls";ring=call()
    worker,_=make_worker(root,monkeypatch,[ring],lambda *a:pytest.fail("answered after claim shutdown"))
    original=module.claim_receipt
    def claim_then_stop(*args,**kwargs):
        path=original(*args,**kwargs)
        worker.stop.set()
        return path
    monkeypatch.setattr(module,"claim_receipt",claim_then_stop)
    assert worker.poll_once()==0
    stored=module.load_receipt(root,ring.receipt_id(ACCOUNT["id"]))
    assert stored["status"]=="unknown" and stored["answered"] is False
    second,_=make_worker(root,monkeypatch,[ring],lambda *a:pytest.fail("replayed shutdown claim"))
    assert second.poll_once()==0


def test_directory_fsync_failure_after_publish_refuses_external_answer(tmp_path,monkeypatch):
    root=tmp_path/"calls";ring=call()
    path=module.receipt_path(root,ring.receipt_id(ACCOUNT["id"]))
    path.parent.mkdir(parents=True)
    original=os.fsync
    def fail_after_publish(fd):
        if path.exists() and stat.S_ISDIR(os.fstat(fd).st_mode):
            raise OSError("synthetic directory durability failure")
        return original(fd)
    monkeypatch.setattr(module.os,"fsync",fail_after_publish)
    worker,_=make_worker(root,monkeypatch,[ring],lambda *a:pytest.fail("answered without durable claim"))
    assert worker.poll_once()==0
    assert path.exists() and module.load_receipt(root,ring.receipt_id(ACCOUNT["id"]))["status"]=="accepted"


def test_selected_intake_plan_preserves_expired_existing_history_and_only_claims_fresh(tmp_path,monkeypatch):
    root=tmp_path/"calls";expired=call("old",expired=True);fresh=call("fresh")
    module.write_receipt(root,expired.receipt_id(ACCOUNT["id"]),{"status":"sent","fixture":"old"})
    sent=[]
    def answer(request):
        sent.append(request)
        return verified(request)
    worker,projected=make_worker(root,monkeypatch,[expired,fresh],answer)
    marker=object()
    facts=[]
    monkeypatch.setattr(module,"configured_read_evaluator",lambda:marker,raising=False)
    def evaluate(selected,operation,payload):
        assert selected is marker and operation=="matrix.plan_inbound_intake"
        assert set(payload)=={"eligibility","receipt_present","stopping"}
        facts.append(payload)
        return {"action":"project_previous" if payload["receipt_present"] else "claim"}
    monkeypatch.setattr(module,"evaluate_result",evaluate,raising=False)
    assert worker.poll_once()==1 and len(sent)==1
    assert projected[0]=={"status":"sent","fixture":"old"}
    assert facts==[{"eligibility":"expired","receipt_present":True,"stopping":False},
                   {"eligibility":"eligible","receipt_present":False,"stopping":False}]


def test_invalid_selected_plan_cannot_claim_expired_or_existing_call(tmp_path,monkeypatch):
    root=tmp_path/"calls";expired=call("expired",expired=True)
    worker,_=make_worker(root,monkeypatch,[expired],lambda *a:pytest.fail("untrusted plan answered expired call"))
    monkeypatch.setattr(module,"configured_read_evaluator",lambda:object(),raising=False)
    monkeypatch.setattr(module,"evaluate_result",lambda *a:{"action":"claim"},raising=False)
    assert worker.poll_once()==0
    assert not module.receipt_path(root,expired.receipt_id(ACCOUNT["id"])).exists()
