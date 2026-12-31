from pathlib import Path
RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_actual_spa_ai_metadata_reset_has_no_token_read_or_save():
    raw=(RUST/"raw_http_head.rs").read_text()
    assert "BodyPolicy::AiSettingsPublic" in raw and "RawDispatch::AiSettingsPublic" in raw
    effect=(RUST/"native_raw_ai_settings_public.rs").read_text()
    assert "same_writer_credential" in effect and "verify_committed" in effect
    store=(RUST/"ai_settings_public.rs").read_text()
    assert "SELECT endpoint,model,updated_at" in store
    assert "SELECT token" not in store and "INSERT" not in store

def test_actual_legacy_ai_metadata_reset_is_owner_scoped_and_public(tmp_path):
    import json,threading
    from http.server import ThreadingHTTPServer
    from urllib.request import Request,urlopen
    from urllib.error import HTTPError
    from universal_userio.http_api import handler
    from universal_userio.service import UserIOService
    from universal_userio.store import SQLiteUserIOStore
    class NoEffects:
        def suggest(self,**kwargs):raise AssertionError("no model")
        def send_reply(self,**kwargs):raise AssertionError("no provider")
    store=SQLiteUserIOStore(tmp_path/"ai-settings.sqlite3")
    service=UserIOService(store,NoEffects(),NoEffects())
    user,access=store.create_user("other-ai-fixture","correct horse battery staple")
    store.set_ai_settings(endpoint="https://owner.example.test/",model="owner-model",token="synthetic-canary",user_id=store.owner().user_id)
    store.set_ai_settings(endpoint="https://other.example.test/",model="other-model",token="synthetic-other-canary",user_id=user.user_id)
    server=ThreadingHTTPServer(("127.0.0.1",0),handler(service,token="fixture-owner-token"))
    threading.Thread(target=server.serve_forever,daemon=True).start()
    def call(path,credential="fixture-owner-token"):
        request=Request(f"http://127.0.0.1:{server.server_port}"+path,data=b"{}",method="POST",
                        headers={"Authorization":"Bearer "+credential,"Content-Type":"application/json"})
        try:
            with urlopen(request,timeout=3) as r:return r.status,json.load(r)
        except HTTPError as e:return e.code,json.load(e)
    try:
        assert call("/v1/ai-settings")== (200,{"endpoint":"https://owner.example.test/","model":"owner-model","has_key":True})
        assert call("/v1/ai-settings",access)==(200,{"endpoint":"https://other.example.test/","model":"other-model","has_key":True})
        assert call("/v1/ai-settings/reset")== (200,{"cleared":True})
        assert call("/v1/ai-settings")== (200,{"endpoint":"","model":"","has_key":False})
        assert call("/v1/ai-settings/reset")== (200,{"cleared":False})
        assert call("/v1/ai-settings",access)==(200,{"endpoint":"https://other.example.test/","model":"other-model","has_key":True})
        assert call("/v1/ai-settings/reset","invalid")[0]==401
    finally:
        server.shutdown();server.server_close();store.close()
