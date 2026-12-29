"""Only already-copied synthetic archives and a real temporary SQLite store."""
import hashlib
import json
from datetime import datetime
import wave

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


@pytest.fixture
def scenario(tmp_path):
    source = tmp_path/"source"; folder = source/CALL; folder.mkdir(parents=True)
    manifest = {"schemaVersion":1,"callId":CALL,"direction":"incoming","complete":True,
                "state":"complete","recordingFailure":None,"sampleRate":8000,
                "startedAt":START,"finishedAt":FINISH,
                "peerFields":{"accountRef":ACCOUNT,"peerRef":ROOM}}
    for filename, value in [
        ("manifest.json",manifest),
        ("transcript.json",{"callId":CALL,"tracks":{"caller":{"segments":[{"text":"fixture"}]},"assistant":{"segments":[]}}}),
        ("transcription-job.json",{"callId":CALL,"status":"COMPLETE"})]:
        (folder/filename).write_text(json.dumps(value))
    for filename in ("transcript.txt","timeline.md"):
        (folder/filename).write_text("synthetic fixture only")
    for track in ("caller","assistant"):
        with wave.open(str(folder/(track+".wav")),"wb") as audio:
            audio.setparams((1,2,8000,0,"NONE","not compressed"))
            audio.writeframes(b"\x01\x00"*80)
    class Publisher:
        def publish(self, *_): raise AssertionError("historical Matrix never uses phone publisher")
    archive=tmp_path/"archive"; checkpoint=tmp_path/"checkpoint.json"
    importer=ArchiveIngress(LocalArchives(source),Publisher(),archive=archive,state=checkpoint,min_free_bytes=0)
    assert importer.sync_once()==1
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


@pytest.mark.parametrize("bad",["manifest_changed","checkpoint_missing_digest","other_direction","foreign_room","ambiguous_owner","no_room","disabled"])
def test_unproven_archive_never_projects(scenario,bad):
    store,archive,checkpoint,conv=scenario
    manifest_path=archive/CALL/"manifest.json"
    manifest=json.loads(manifest_path.read_text())
    state=json.loads(checkpoint.read_text())
    if bad=="manifest_changed":
        manifest["startedAt"]="2026-10-15T00:00:00+00:00"
    elif bad=="checkpoint_missing_digest":
        state["calls"][CALL].pop("source_signature")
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
    if bad in {"manifest_changed","other_direction","foreign_room"}:
        original=json.loads(manifest_path.read_text())
        manifest_path.write_text(json.dumps(manifest))
        if bad!="manifest_changed":
            raw=manifest_path.read_bytes()
            entry=state["calls"][CALL]
            entry["source_signature"][1]=hashlib.sha256(raw).hexdigest()
            entry["bytes"]+=len(raw)-len(json.dumps(original).encode())
    checkpoint.write_text(json.dumps(state))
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
         "--archive",str(archive),"--checkpoint",str(checkpoint),"--call-id",CALL]
    dry=subprocess.check_output(cmd,text=True)
    assert json.loads(dry)["status"]=="ready_for_apply_policy_check" and rows(store)==[]
    result=subprocess.check_output(cmd+["--apply"],text=True)
    assert json.loads(result)["status"]=="projected" and len(rows(store))==1
    assert json.loads(subprocess.check_output(cmd+["--apply"],text=True))["status"]=="already_projected"


def test_archive_change_during_writer_fence_rolls_back_message_and_binding(scenario,monkeypatch):
    store,archive,_,_=scenario
    original=store.ingest
    def change_after_insert(*args,**kw):
        result=original(*args,**kw)
        path=archive/CALL/"manifest.json"
        path.write_bytes(path.read_bytes()+b"\n")
        return result
    monkeypatch.setattr(store,"ingest",change_after_insert)
    assert project(scenario)=="skipped_projection_failed"
    assert rows(store)==[]
    assert not store._connection.execute("SELECT 1 FROM settings WHERE key=?",("matrix_archive_history_v1:"+CALL,)).fetchone()
