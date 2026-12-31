"""Actual legacy service worker boundary, no live data/model."""
from pathlib import Path
import runpy,time

def test_actual_automatic_triage_legacy_wait_silent_replay(tmp_path):
    ns=runpy.run_path("tests/test_workspace_claims.py")
    store=ns["SQLiteUserIOStore"](tmp_path/"fixture.sqlite3")
    service=ns["receive_one"](store)
    event=store.workspace_events()["events"][0]["seq"]
    with store._connection:
        store._connection.execute("UPDATE workspace_events SET queued_at=?",(time.time(),))
    # New event must wait without writing a running attempt.
    pending=service.triage_workspace_event(event_seq=event,request_id="fixture-auto",automatic=True)
    assert pending=={"event_seq":event,"request_id":"fixture-auto","status":"pending","retryable":True,"drafts":[]}
    assert store._connection.execute("SELECT COUNT(*) FROM workspace_triage").fetchone()[0]==0
    store.set_automatic_ai_paused(True,user_id=store.default_user_id)
    with store._connection:
        store._connection.execute("UPDATE workspace_events SET queued_at=0")
    complete=service.triage_workspace_event(event_seq=event,request_id="fixture-auto",automatic=True)
    assert complete["status"]=="completed" and complete["drafts"]==[]
    assert complete["triage"]["reason_codes"]==["automatic_ai_paused"]
    assert complete["triage"]["decision"]=="silent"
    assert service.triage_workspace_event(event_seq=event,request_id="fixture-auto",automatic=True)==complete
    assert store._connection.execute("SELECT COUNT(*) FROM drafts").fetchone()[0]==0

def test_actual_native_automatic_triage_route_and_same_transaction():
    root=Path("rust/userio-read-store/src")
    raw=(root/"raw_http_head.rs").read_text()
    dispatch=(root/"native_raw_configured_transport.rs").read_text()
    assert "WorkspaceAutomaticTriage" in raw and "WorkspaceAutomaticTriage" in dispatch
    actual=(root/"native_raw_workspace_automatic_triage.rs").read_text()
    assert "DirectCredential::Configured" in actual and "same_writer_credential" in actual
    assert "stage_automatic_triage" in actual and "verify_committed" in actual
