"""Only already-copied synthetic archives and a real temporary SQLite store."""
import hashlib
import json
from datetime import datetime

import pytest

from universal_userio.agentcall_archive_ingress import ArchiveIngress, LocalArchives
from universal_userio.call_audio import recording, enrich
from universal_userio.contracts import InboxMessage
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

CALL = "11111111-2222-4333-8444-555555555555"
ACCOUNT = "matrix:fixture-archive"
ROOM = "!synthetic:fixture.invalid"
START = "2026-10-14T00:00:00+00:00"
FINISH = "2026-10-14T00:00:01+00:00"


@pytest.fixture(params=["imported","preimport"])
def scenario(tmp_path,request):
    from unittest.mock import patch
    from universal_userio.voice import agentcall_recording
    source = tmp_path/"source"; source.mkdir(mode=0o700)
    folder = source/CALL
    class FixtureDatetime:
        values = iter((datetime.fromisoformat(START),datetime.fromisoformat(FINISH)))
        @classmethod
        def now(cls, _tz):
            return next(cls.values)
    clock = [0.0]
    with patch.object(agentcall_recording,"datetime",FixtureDatetime):
        writer=agentcall_recording.CallRecorder(CALL,"incoming",{"accountRef":ACCOUNT,"peerRef":ROOM},source,clock=lambda:clock[0])
        writer.incoming(b"\x01\x00"*80)
        writer.outgoing(b"\x02\x00"*80)
        clock[0]=1.0
        manifest=writer.finish()
    assert json.loads(manifest.read_text())["recordingFailure"] == ""
    for filename, value in [
        ("transcript.json",{"callId":CALL,"tracks":{"caller":{"segments":[{"text":"fixture"}]},"assistant":{"segments":[]}}}),
        ("transcription-job.json",{"callId":CALL,"status":"COMPLETE"})]:
        (folder/filename).write_text(json.dumps(value))
    for filename in ("transcript.txt","timeline.md"):
        (folder/filename).write_text("synthetic fixture only")
    class Publisher:
        def publish(self, *_): raise AssertionError("historical Matrix never uses phone publisher")
    archive=tmp_path/"archive"; checkpoint=tmp_path/"checkpoint.json"
    if request.param == "imported":
        importer=ArchiveIngress(LocalArchives(source),Publisher(),archive=archive,state=checkpoint,min_free_bytes=0)
        assert importer.sync_once()==1
    else:
        source.rename(archive)
        assert not checkpoint.exists()
    store=SQLiteUserIOStore(tmp_path/"fixture.sqlite")
    store.register_account(account_id=ACCOUNT,provider="matrix",display_name="Synthetic",
                           can_read=True,can_reply=False,credential_ref="synthetic:matrix")
    svc=UserIOService(store,object(),object())
    conv,_=svc.receive(InboxMessage(ACCOUNT,"fixture-message","@synthetic:fixture.invalid",
            "room exists",datetime.fromisoformat(START).timestamp()-10,
            peer_id=ROOM,direction="incoming",conversation_kind="direct",reconciliation=True),
            route_id="matrix-read-only",account_ref=ACCOUNT,passive=True)
    yield store,archive,checkpoint,conv
    store.close()


def project(scenario, *, apply=True):
    from universal_userio.matrix_archive_history import project_imported_archive
    store,archive,checkpoint,_=scenario
    return project_imported_archive(store,archive=archive,checkpoint=checkpoint,call_id=CALL,apply=apply)


def rows(store):
    return [dict(row) for row in store._connection.execute(
        "SELECT m.message_id,m.sender,m.body,m.direction,m.received_at,c.account_ref,c.peer_id,m.deleted_at "
        "FROM messages m JOIN conversations c ON c.user_id=m.user_id AND c.id=m.conversation_id "
        "WHERE m.sender=?",(CALL,))]


def test_preimport_archive_without_checkpoint_projects(scenario):
    store,archive,checkpoint,_=scenario
    checkpoint.unlink(missing_ok=True)
    assert project(scenario,apply=False)=="ready" and rows(store)==[]
    assert project(scenario)=="projected" and len(rows(store))==1
    assert project(scenario)=="already_projected"


def test_completed_imported_native_recording_project_once_and_readback(scenario,monkeypatch):
    from universal_userio import call_audio
    store,archive,checkpoint,conv=scenario
    assert project(scenario,apply=False)=="ready" and rows(store)==[]
    assert project(scenario)=="projected"
    event=rows(store)
    assert len(event)==1 and event[0]["direction"]=="system"
    assert event[0]["body"]=="Запись входящего звонка Matrix"
    assert event[0]["received_at"]==datetime.fromisoformat(START).timestamp()
    assert event[0]["account_ref"]==ACCOUNT and event[0]["peer_id"]==ROOM
    assert project(scenario)=="already_projected" and rows(store)==event
    message={**event[0],"source":ACCOUNT,"conversation_id":conv}
    conversation={"id":conv,"source":ACCOUNT,"account_ref":ACCOUNT,"peer_id":ROOM}
    assert recording(conversation,message,root=archive,user_id=store.default_user_id,store=store)["complete"]
    monkeypatch.setattr(call_audio,"ARCHIVE",archive)
    enriched=enrich({**conversation,"messages":[message]},user_id=store.default_user_id,store=store)
    assert enriched["messages"][0]["call_audio"]["complete"]
    claim=json.loads(store._connection.execute("SELECT value FROM settings WHERE key=?",("matrix_archive_history_v1:"+CALL,)).fetchone()[0])
    assert claim["started_at"]==START and claim["finished_at"]==FINISH
    assert claim["manifest_sha256"]==hashlib.sha256((archive/CALL/"manifest.json").read_bytes()).hexdigest()
    from universal_userio.agentcall_archive_ingress import FILES
    assert claim["file_sha256"]=={name:hashlib.sha256((archive/CALL/name).read_bytes()).hexdigest() for name in FILES}


@pytest.mark.parametrize("bad",["manifest_changed","recording_failure","other_direction","foreign_room","ambiguous_owner","no_room","disabled"])
def test_unproven_archive_never_projects(scenario,bad):
    store,archive,checkpoint,conv=scenario
    manifest_path=archive/CALL/"manifest.json"
    manifest=json.loads(manifest_path.read_text())
    if bad=="manifest_changed":
        manifest["startedAt"]="2026-10-15T00:00:00+00:00"
    elif bad=="recording_failure":
        manifest["recordingFailure"]="capture_failed"
    elif bad=="other_direction":
        manifest["direction"]="outgoing"
    elif bad=="foreign_room":
        manifest["peerFields"]["peerRef"]="!foreign:fixture.invalid"
    elif bad=="ambiguous_owner":
        store.register_account(account_id=ACCOUNT,provider="matrix",display_name="Other",can_read=True,can_reply=False,
                               credential_ref="synthetic:other",user_id="other-fixture-user")
    elif bad=="no_room":
        with store._connection: store._connection.execute("DELETE FROM conversations WHERE id=?",(conv,))
    else:
        with store._connection: store._connection.execute("UPDATE provider_accounts SET enabled=0 WHERE id=?",(ACCOUNT,))
    if bad in {"manifest_changed","recording_failure","other_direction","foreign_room"}:
        manifest_path.write_text(json.dumps(manifest))
    assert project(scenario).startswith("skipped")
    assert rows(store)==[]


def test_no_revival_no_unrelated_transaction_and_old_event(scenario):
    store,archive,checkpoint,conv=scenario
    store._connection.execute("BEGIN IMMEDIATE")
    try:
        assert project(scenario)=="skipped_transaction_busy"
        assert store._connection.in_transaction
    finally: store._connection.rollback()
    svc=UserIOService(store,object(),object())
    svc.receive(InboxMessage(ACCOUNT,"matrixcall-older-answered",CALL,
                "Входящий звонок принят через Matrix",datetime.fromisoformat(START).timestamp(),
                peer_id=ROOM,direction="system",conversation_kind="direct",reconciliation=True),
                route_id="matrix-read-only",account_ref=ACCOUNT,passive=True)
    assert project(scenario)=="skipped_existing_call_event"
    assert len(rows(store))==1


def test_claim_atomic_rollback_tombstone_and_foreign_audio(scenario,monkeypatch):
    from universal_userio import call_audio
    store,archive,checkpoint,conv=scenario
    original=store.ingest
    def fail(*args,**kw):
        original(*args,**kw)
        raise ValueError("synthetic failure before outer commit")
    monkeypatch.setattr(store,"ingest",fail)
    assert project(scenario)=="skipped_projection_failed" and rows(store)==[]
    assert not store._connection.execute("SELECT 1 FROM settings WHERE key=?",("matrix_archive_history_v1:"+CALL,)).fetchone()
    monkeypatch.setattr(store,"ingest",original)
    before=store._connection.execute("SELECT sender,updated_at FROM conversations WHERE id=?",(conv,)).fetchone()
    assert project(scenario)=="projected"
    after=store._connection.execute("SELECT sender,updated_at FROM conversations WHERE id=?",(conv,)).fetchone()
    assert tuple(after)==tuple(before)
    message={**rows(store)[0],"source":ACCOUNT,"conversation_id":conv}
    conversation={"id":conv,"source":ACCOUNT,"account_ref":ACCOUNT,"peer_id":ROOM}
    assert call_audio.recording(conversation,message,root=archive,user_id="foreign",store=store) is None
    assert call_audio.recording(conversation,message,root=archive,user_id=store.default_user_id,store=None) is None
    with store._connection:
        store._connection.execute("UPDATE messages SET deleted_at=1 WHERE message_id=?",(message["message_id"],))
    assert project(scenario)=="skipped_receipt_or_event_collision"
    assert len(rows(store))==1 and rows(store)[0]["deleted_at"]==1


def test_post_projection_manifest_change_blocks_audio(scenario):
    store,archive,_,conv=scenario
    assert project(scenario)=="projected"
    message={**rows(store)[0],"source":ACCOUNT,"conversation_id":conv}
    conversation={"id":conv,"source":ACCOUNT,"account_ref":ACCOUNT,"peer_id":ROOM}
    assert recording(conversation,message,root=archive,user_id=store.default_user_id,store=store)
    manifest=archive/CALL/"manifest.json"
    manifest.write_bytes(manifest.read_bytes()+b"\n")
    assert recording(conversation,message,root=archive,user_id=store.default_user_id,store=store) is None


def test_cli_dry_run_readonly_then_explicit_apply(scenario):
    import subprocess,sys
    store,archive,checkpoint,_=scenario
    cmd=[sys.executable,"-m","universal_userio.matrix_archive_history","--database",store._path,
         "--archive",str(archive),"--call-id",CALL]
    dry=subprocess.check_output(cmd,text=True)
    assert json.loads(dry)["status"]=="ready_for_apply_policy_check" and rows(store)==[]
    assert len(json.loads(dry)["fingerprint"])==64
    result=subprocess.check_output(cmd+["--apply"],text=True)
    assert json.loads(result)["status"]=="projected" and len(rows(store))==1
    assert json.loads(subprocess.check_output(cmd+["--apply"],text=True))["status"]=="already_projected"


@pytest.mark.parametrize("changed",["manifest.json","caller.wav","transcript.json"])
def test_archive_change_during_writer_fence_rolls_back_message_and_binding(scenario,monkeypatch,changed):
    store,archive,_,_=scenario
    original=store.ingest
    def change_after_insert(*args,**kw):
        result=original(*args,**kw)
        path=archive/CALL/changed
        raw=path.read_bytes()
        if changed.endswith(".wav"):
            path.write_bytes(raw[:44]+bytes([raw[44]^1])+raw[45:])
        else:
            path.write_bytes(raw+b"\n")
        return result
    monkeypatch.setattr(store,"ingest",change_after_insert)
    assert project(scenario)=="skipped_projection_failed"
    assert rows(store)==[]
    assert not store._connection.execute("SELECT 1 FROM settings WHERE key=?",("matrix_archive_history_v1:"+CALL,)).fetchone()

def test_old_checkpoint_without_signature_and_legacy_receipt_remain_compatible(scenario):
    store,archive,checkpoint,conv=scenario
    checkpoint.write_text("{}")
    assert project(scenario)=="projected"
    key="matrix_archive_history_v1:"+CALL
    claim=json.loads(store._connection.execute("SELECT value FROM settings WHERE key=?",(key,)).fetchone()[0])
    claim.pop("file_sha256")
    claim.update(schema="matrix-imported-recording-v1",fingerprint="a"*64)
    with store._connection:
        store._connection.execute("UPDATE settings SET value=? WHERE key=?",(json.dumps(claim,sort_keys=True,separators=(",",":")),key))
    assert project(scenario)=="already_projected"
    message={**rows(store)[0],"source":ACCOUNT,"conversation_id":conv}
    conversation={"id":conv,"source":ACCOUNT,"account_ref":ACCOUNT,"peer_id":ROOM}
    assert recording(conversation,message,root=archive,user_id=store.default_user_id,store=store)


def test_legacy_null_recording_failure_remains_supported(scenario):
    store,archive,_,_=scenario
    path=archive/CALL/"manifest.json"
    manifest=json.loads(path.read_text())
    manifest["recordingFailure"]=None
    path.write_text(json.dumps(manifest))
    assert project(scenario)=="projected" and len(rows(store))==1


def _peer_core_fixture(calls, fail_on=None):
    def evaluate(raw):
        request=json.loads(raw)
        assert request["operation"] == "peer.conversation_key"
        assert request["input"] == {
            "source":ACCOUNT,"account_ref":ACCOUNT,"peer_id":ROOM,"sender":CALL,
            "sender_folded":CALL.casefold(),"telegram_numeric_peer":False,"native_sms":False,
        }
        calls.append(request["input"])
        if len(calls) == fail_on:
            raise RuntimeError("synthetic native failure")
        return json.dumps({"version":1,"request_id":request["request_id"],"ok":True,
                           "result":{"conversation_key":ACCOUNT+":"+ROOM}}).encode()
    return evaluate


def test_archive_planner_uses_selected_core_and_rolls_back_failed_readback(scenario):
    store,_,_,_=scenario
    calls=[]
    store._core_read_evaluator=_peer_core_fixture(calls,fail_on=3)
    assert project(scenario,apply=False)=="ready"
    assert len(calls)==1
    assert project(scenario)=="skipped_projection_failed"
    assert len(calls)==3 and rows(store)==[]
    assert not store._connection.execute("SELECT 1 FROM settings WHERE key=?",
                                         ("matrix_archive_history_v1:"+CALL,)).fetchone()
    store._core_read_evaluator=_peer_core_fixture(calls)
    assert project(scenario)=="projected" and len(rows(store))==1
    assert project(scenario)=="already_projected" and len(calls)==6


@pytest.mark.parametrize("apply",[False,True])
def test_archive_cli_selects_core_once_for_exact_ids(scenario,monkeypatch,capsys,apply):
    import sys
    from universal_userio import matrix_archive_history
    from universal_userio import rust_core_binding
    store,archive,_,_=scenario
    calls=[]; selections=[]
    def select():
        selections.append(True)
        return _peer_core_fixture(calls)
    monkeypatch.setattr(rust_core_binding,"configured_read_evaluator",select)
    cmd=["archive-history","--database",store._path,"--archive",str(archive),"--call-id",CALL]
    monkeypatch.setattr(sys,"argv",cmd+(["--apply"] if apply else []))
    matrix_archive_history.main()
    assert selections==[True]
    assert len(calls)==(2 if apply else 1)
    assert json.loads(capsys.readouterr().out)["status"] == ("projected" if apply else "ready_for_apply_policy_check")
    assert len(rows(store))==int(apply)


def test_archive_cli_native_binding_unavailable_refuses_before_opening_db(scenario,monkeypatch):
    import sys
    from universal_userio import matrix_archive_history
    from universal_userio import rust_core_binding
    store,archive,_,_=scenario
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION","rust")
    def missing(module):
        assert module=="_userio_core"
        raise ImportError("synthetic missing native module")
    monkeypatch.setattr(rust_core_binding.importlib,"import_module",missing)
    for apply in (False,True):
        cmd=["archive-history","--database",store._path,"--archive",str(archive),"--call-id",CALL]
        monkeypatch.setattr(sys,"argv",cmd+(["--apply"] if apply else []))
        with pytest.raises(RuntimeError,match="rust_core_binding_unavailable"):
            matrix_archive_history.main()
        assert rows(store)==[]
    assert not store._connection.execute("SELECT 1 FROM settings WHERE key=?",
                                         ("matrix_archive_history_v1:"+CALL,)).fetchone()
