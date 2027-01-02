from pathlib import Path
RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_actual_spa_cached_triage_uses_current_owner_and_existing_maintenance():
    raw=(RUST/"raw_http_head.rs").read_text()
    assert "BodyPolicy::SecretaryTriage" in raw and "RawDispatch::SecretaryTriage" in raw
    effect=(RUST/"native_raw_secretary_triage.rs").read_text()
    assert "same_writer_credential" in effect and "verify_committed" in effect
    store=(RUST/"secretary_cached_triage.rs").read_text()
    assert "stage_selected_summary_maintenance_receipt" in store and "secretary_overview" in store

def test_actual_legacy_cached_triage_does_not_repeat_model_or_side_effect(tmp_path):
    import json,threading
    from http.server import ThreadingHTTPServer
    from urllib.request import Request,urlopen
    from test_context_settings import Generator,Outbox,conversation
    from universal_userio.store import SQLiteUserIOStore
    from universal_userio.service import UserIOService
    from universal_userio.http_api import handler
    class Cached(Generator):
        summary_calls=0
        triage_calls=0
        def summarize_conversation(self,**kwargs):
            self.summary_calls+=1
            return "Persisted fixture summary."
        def triage_with_context(self,**kwargs):
            self.triage_calls+=1
            return super().triage_with_context(**kwargs)
    generator=Cached()
    store=SQLiteUserIOStore(tmp_path/"cached.sqlite3")
    service=UserIOService(store,generator,Outbox())
    cid=conversation(store,service)
    before=service.triage_conversation_secretary(conversation_id=cid,actor="owner")
    assert before["summary"] and before["triage"]["status"]=="completed"
    counts=(generator.summary_calls,generator.triage_calls)
    server=ThreadingHTTPServer(("127.0.0.1",0),handler(service,token="fixture-owner-token"))
    threading.Thread(target=server.serve_forever,daemon=True).start()
    try:
        req=Request(f"http://127.0.0.1:{server.server_port}/v1/conversations/{cid}/secretary/triage",data=b"{}",method="POST",
            headers={"Authorization":"Bearer fixture-owner-token","Content-Type":"application/json"})
        with urlopen(req,timeout=3) as response:
            result=json.load(response)
            assert response.status==200
        assert result["ok"] and result["triage"]==before["triage"] and result["summary"]==before["summary"]
        assert (generator.summary_calls,generator.triage_calls)==counts
    finally:
        server.shutdown();server.server_close();store.close()
