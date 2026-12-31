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
    facts=[];checkpoints=[]
    monkeypatch.setattr(module,"configured_read_evaluator",lambda:marker,raising=False)
    def evaluate(selected,operation,payload):
        assert selected is marker
        if operation=="matrix.plan_inbound_checkpoint":
            checkpoints.append(payload)
            return {"advance":True}
        if operation=="matrix.verify_answer_receipt":
            return {"verified": True}
        assert operation=="matrix.plan_inbound_intake"
        assert set(payload)=={"eligibility","receipt_present","stopping"}
        facts.append(payload)
        return {"action":"project_previous" if payload["receipt_present"] else "claim"}
    monkeypatch.setattr(module,"evaluate_result",evaluate,raising=False)
    assert worker.poll_once()==1 and len(sent)==1
    assert projected[0]=={"status":"sent","fixture":"old"}
    assert facts==[{"eligibility":"expired","receipt_present":True,"stopping":False},
                   {"eligibility":"eligible","receipt_present":False,"stopping":False}]
    assert checkpoints==[{"all_processed":True,"stopping":False}]
    assert worker._cursors[ACCOUNT["id"]]=="synthetic-cursor"


def test_invalid_selected_plan_cannot_claim_expired_or_existing_call(tmp_path,monkeypatch):
    root=tmp_path/"calls";expired=call("expired",expired=True)
    worker,_=make_worker(root,monkeypatch,[expired],lambda *a:pytest.fail("untrusted plan answered expired call"))
    monkeypatch.setattr(module,"configured_read_evaluator",lambda:object(),raising=False)
    monkeypatch.setattr(module,"evaluate_result",lambda *a:{"action":"claim"},raising=False)
    assert worker.poll_once()==0
    assert not module.receipt_path(root,expired.receipt_id(ACCOUNT["id"])).exists()


def replay_reader(worker,batch,observed):
    class Reader:
        def poll(self,cursor):
            observed.append(cursor)
            return (batch,"c1") if cursor=="c0" else ([],"c2")
    worker.reader_factory=lambda *a:Reader()
    worker._cursors[ACCOUNT["id"]]="c0"


def test_failed_preclaim_call_does_not_drop_later_ring_or_advance_checkpoint(tmp_path,monkeypatch):
    root=tmp_path/"calls";bad=call("first");good=call("second")
    sent=[];cursors=[]
    def answer(request):
        sent.append(request)
        return verified(request)
    worker,_=make_worker(root,monkeypatch,[],answer)
    replay_reader(worker,[bad,good],cursors)
    original=module.build_answer_request
    failed=False
    def build(ring,*args,**kwargs):
        nonlocal failed
        if ring is bad and not failed:
            failed=True
            raise RuntimeError("synthetic preclaim failure")
        return original(ring,*args,**kwargs)
    monkeypatch.setattr(module,"build_answer_request",build)
    assert worker.poll_once()==1 and len(sent)==1
    assert worker._cursors[ACCOUNT["id"]]=="c0"
    assert module.load_receipt(root,bad.receipt_id(ACCOUNT["id"])) is None
    assert module.load_receipt(root,good.receipt_id(ACCOUNT["id"]))["status"]=="sent"
    assert worker.poll_once()==1 and len(sent)==2
    assert worker._cursors[ACCOUNT["id"]]=="c1"
    assert module.load_receipt(root,bad.receipt_id(ACCOUNT["id"]))["status"]=="sent"
    assert worker.poll_once()==0 and len(sent)==2
    assert cursors==["c0","c0","c1"]
    assert worker._cursors[ACCOUNT["id"]]=="c2"


def test_projection_failure_retains_checkpoint_without_repeating_answer(tmp_path,monkeypatch):
    root=tmp_path/"calls";ring=call();sent=[];cursors=[];projections=[]
    def answer(request):
        sent.append(request)
        return verified(request)
    worker,_=make_worker(root,monkeypatch,[],answer)
    replay_reader(worker,[ring],cursors)
    def project(record,**kwargs):
        projections.append(record)
        if len(projections)==1:raise RuntimeError("synthetic local projection failure")
    worker._project_verified_history=project
    assert worker.poll_once()==1 and len(sent)==1
    assert worker._cursors[ACCOUNT["id"]]=="c0"
    assert module.load_receipt(root,ring.receipt_id(ACCOUNT["id"]))["status"]=="sent"
    assert worker.poll_once()==0 and len(sent)==1
    assert len(projections)==2 and cursors==["c0","c0"]
    assert worker._cursors[ACCOUNT["id"]]=="c1"


def test_shutdown_midbatch_does_not_advance_cursor(tmp_path,monkeypatch):
    root=tmp_path/"calls";one=call("one");two=call("two");sent=[];cursors=[]
    def answer(request):
        sent.append(request)
        worker.stop.set()
        return verified(request)
    worker,_=make_worker(root,monkeypatch,[],answer)
    replay_reader(worker,[one,two],cursors)
    assert worker.poll_once()==1 and len(sent)==1
    assert worker._cursors[ACCOUNT["id"]]=="c0"
    assert module.load_receipt(root,one.receipt_id(ACCOUNT["id"]))["status"]=="sent"
    assert not module.receipt_path(root,two.receipt_id(ACCOUNT["id"])).exists()


def test_completed_unknown_receipt_advances_checkpoint_without_replaying_answer(tmp_path,monkeypatch):
    root=tmp_path/"calls";ring=call();sent=[];cursors=[]
    def answer(request):
        sent.append(request)
        raise TimeoutError("synthetic lost answer receipt")
    worker,_=make_worker(root,monkeypatch,[],answer)
    replay_reader(worker,[ring],cursors)
    assert worker.poll_once()==0 and len(sent)==1
    assert module.load_receipt(root,ring.receipt_id(ACCOUNT["id"]))["status"]=="unknown"
    assert worker._cursors[ACCOUNT["id"]]=="c1"
    assert worker.poll_once()==0 and len(sent)==1 and cursors==["c0","c1"]


def test_selected_checkpoint_plan_receives_only_settlement_facts_and_cannot_advance_bad_batch(tmp_path,monkeypatch):
    root=tmp_path/"calls";ring=call();sent=[];cursors=[];checkpoint=[]
    def answer(request):
        sent.append(request)
        return verified(request)
    worker,_=make_worker(root,monkeypatch,[],answer)
    replay_reader(worker,[ring],cursors)
    original=module.build_answer_request
    marker=object()
    monkeypatch.setattr(module,"configured_read_evaluator",lambda:marker)
    def evaluate(selected,operation,payload):
        assert selected is marker
        if operation=="matrix.plan_inbound_intake":
            return {"action":"project_previous" if payload["receipt_present"] else "claim"}
        if operation=="matrix.verify_answer_receipt":
            return {"verified": True}
        assert operation=="matrix.plan_inbound_checkpoint"
        assert set(payload)=={"all_processed","stopping"}
        checkpoint.append(payload)
        # Malformed evaluator proposes progress for the unsuccessful batch.
        return {"advance":True}
    monkeypatch.setattr(module,"evaluate_result",evaluate)
    def fail(*args,**kwargs):
        raise RuntimeError("synthetic preclaim failure")
    monkeypatch.setattr(module,"build_answer_request",fail)
    assert worker.poll_once()==0 and not sent
    assert worker._cursors[ACCOUNT["id"]]=="c0"
    assert checkpoint==[{"all_processed":False,"stopping":False}]
    monkeypatch.setattr(module,"build_answer_request",original)
    assert worker.poll_once()==1 and len(sent)==1
    assert checkpoint[-1]=={"all_processed":True,"stopping":False}
    assert worker._cursors[ACCOUNT["id"]]=="c1"


def test_shutdown_during_selected_checkpoint_cannot_publish_new_cursor(tmp_path,monkeypatch):
    root=tmp_path/"calls";cursors=[]
    worker,_=make_worker(root,monkeypatch,[],lambda *a:pytest.fail("empty batch answered"))
    replay_reader(worker,[],cursors)
    monkeypatch.setattr(module,"configured_read_evaluator",lambda:object())
    def evaluate(selected,operation,payload):
        assert operation=="matrix.plan_inbound_checkpoint"
        assert payload=={"all_processed":True,"stopping":False}
        worker.stop.set()
        return {"advance":True}
    monkeypatch.setattr(module,"evaluate_result",evaluate)
    assert worker.poll_once()==0
    assert worker._cursors[ACCOUNT["id"]]=="c0"


@pytest.mark.parametrize("accepted", [True, False])
def test_selected_receipt_verification_controls_existing_claim_lifecycle(tmp_path, monkeypatch, accepted):
    root = tmp_path / "calls"
    ring = call()
    sent = []
    def answer(request):
        sent.append(request)
        return verified(request)
    worker, projected = make_worker(root, monkeypatch, [ring], answer)
    marker = object()
    seen = []
    monkeypatch.setattr(module, "configured_read_evaluator", lambda: marker)
    def evaluate(selected, operation, payload):
        assert selected is marker
        if operation == "matrix.plan_inbound_intake":
            return {"action": "project_previous" if payload["receipt_present"] else "claim"}
        if operation == "matrix.plan_inbound_checkpoint":
            return {"advance": payload["all_processed"] and not payload["stopping"]}
        assert operation == "matrix.verify_answer_receipt"
        seen.append(payload)
        return {"verified": accepted}
    monkeypatch.setattr(module, "evaluate_result", evaluate)
    assert worker.poll_once() == int(accepted)
    assert len(sent) == 1
    assert len(seen) == 1
    assert seen[0]["engine_call_id"] == sent[0]["call"]["engine_call_id"]
    assert seen[0]["receipt"] == verified(sent[0])
    record = module.load_receipt(root, ring.receipt_id(ACCOUNT["id"]))
    assert record["status"] == ("sent" if accepted else "unknown")
    assert record["answered"] is accepted
    assert len(projected) == int(accepted)
    # A rejected receipt still retains the previously durable claim.
    assert worker.poll_once() == 0
    assert len(sent) == 1


def test_selected_receipt_malformed_result_cannot_mark_answered(monkeypatch):
    monkeypatch.setattr(module, "configured_read_evaluator", lambda: object())
    receipt = {"type":"receipt","state":"answered","callId":"fixture-engine","turns":1,
               "text":"synthetic","cleanup_acknowledged":True,"local_speech_acknowledged":True}
    for bad in [{"verified":1}, {"verified":True, "extra":"data"}, {}, None]:
        monkeypatch.setattr(module, "evaluate_result", lambda *args: bad)
        assert module.verified_answer_receipt(receipt, "fixture-engine") is False
