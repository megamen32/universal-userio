from pathlib import Path
RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_actual_spa_local_create_uses_shared_key_insert_and_owner_receipt():
    raw=(RUST/"raw_http_head.rs").read_text()
    assert "BodyPolicy::LocalConversationCreate" in raw and "RawDispatch::LocalConversationCreate" in raw
    effect=(RUST/"primary_direct_http_local_create.rs").read_text()
    assert "same_writer_local_create_credential" in effect and "stage_owner_expiry" in effect
    assert "verify_committed" in effect
    assert "stage_local_create" in effect

def test_actual_legacy_local_create_http_same_owner_and_no_provider(tmp_path):
    import json,threading,hashlib
    from http.server import ThreadingHTTPServer
    from urllib.request import Request,urlopen
    from urllib.error import HTTPError
    from universal_userio.http_api import handler
    from universal_userio.service import UserIOService
    from universal_userio.store import SQLiteUserIOStore
    class NoEffects:
        def suggest(self,**kwargs):raise AssertionError("no model")
        def send_reply(self,**kwargs):raise AssertionError("no provider")
    store=SQLiteUserIOStore(tmp_path/"local-create.sqlite3")
    service=UserIOService(store,NoEffects(),NoEffects())
    other,token=store.create_user("other-create","correct horse battery staple")
    server=ThreadingHTTPServer(("127.0.0.1",0),handler(service,token="fixture-owner-token"))
    threading.Thread(target=server.serve_forever,daemon=True).start()
    def call(body,credential="fixture-owner-token"):
        request=Request(f"http://127.0.0.1:{server.server_port}/v1/conversations",data=json.dumps(body).encode(),method="POST",
                        headers={"Authorization":"Bearer "+credential,"Content-Type":"application/json"})
        try:
            with urlopen(request,timeout=3) as r:return r.status,json.load(r)
        except HTTPError as e:return e.code,json.load(e)
    try:
        for source in ["telegram","matrix","whatsapp","phone","sms","max","email","gmail:fixture","dion"]:
            sender=" Straße@example.test " if source in {"email","gmail:fixture"} else " fixture-peer "
            status,record=call({"source":source,"sender":sender,"account_ref":"not-a-grant"})
            assert status==201
            chat=record["conversation"]
            key="email:"+sender.strip().casefold() if source in {"email","gmail:fixture"} else source+":"+sender.strip()
            expected="conv_"+hashlib.sha256((store.owner().user_id+"\0"+key).encode()).hexdigest()[:24]
            assert chat["id"]==expected and chat["account_ref"]=="" and chat["messages"]==[] and chat["drafts"]==[]
            assert call({"source":source,"sender":sender})[1]["conversation"]["id"]==expected
            assert call({"source":source,"sender":sender},token)[1]["conversation"]["id"]!=expected
        assert call({"source":"unsupported","sender":"x"})[0]==400
        assert call({"source":"sms","sender":""})[0]==400
    finally:
        server.shutdown();server.server_close();store.close()
