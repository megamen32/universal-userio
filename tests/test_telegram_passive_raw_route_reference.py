"""Exact legacy passive HTTP route must retain one authenticated native effect."""
from pathlib import Path
ROOT=Path(__file__).resolve().parents[1]
def test_raw_passive_route_reaches_durable_ingress_without_generic_fallback():
    legacy=(ROOT/"src/universal_userio/http_api.py").read_text()
    assert "result = ingest(service, matches[0], self._json(), time.time())" in legacy
    raw=(ROOT/"rust/userio-read-store/src/raw_http_head.rs").read_text()
    assert "BodyPolicy::PassiveTelegram" in raw and "RawDispatch::PassiveTelegram" in raw
    transport=(ROOT/"rust/userio-read-store/src/native_raw_configured_transport.rs").read_text()
    dispatch=(ROOT/"rust/userio-read-store/src/native_raw_configured_dispatch.rs").read_text()
    assert "RawDispatch::PassiveTelegram(pending)" in dispatch
    assert "commit_passive_telegram_with_body" in transport
    assert "passive_only" in transport
    listener=(ROOT/"rust/userio-native-server/src/configured_raw_listener.rs").read_text()
    assert '202 => (202, "Accepted", reply.body)' in listener

def test_actual_legacy_http_passive_scope_replay_and_refusal(tmp_path,monkeypatch):
    import json
    from http.client import HTTPConnection
    from http.server import HTTPServer
    from threading import Thread
    from universal_userio.http_api import handler
    from universal_userio.service import UserIOService
    from universal_userio.store import SQLiteUserIOStore
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION","python")
    store=SQLiteUserIOStore(tmp_path/"fictional.db")
    account="telegram:fixture"
    store.register_account(account_id=account,provider="telegram",display_name="fixture",can_read=True,can_reply=False,credential_ref="fixture-ref")
    token=tmp_path/"fixture-token"
    token.write_text("synthetic-inbound-token")
    monkeypatch.setenv("USERIO_INBOUND_CONNECTORS",json.dumps([{"user_id":store.default_user_id,"account_ref":account,"token_file":str(token)}]))
    service=UserIOService(store,None,None)
    server=HTTPServer(("127.0.0.1",0),handler(service,token="synthetic-service-token"))
    thread=Thread(target=server.serve_forever,daemon=True);thread.start()
    def call(path,payload,bearer="synthetic-inbound-token"):
        connection=HTTPConnection("127.0.0.1",server.server_port,timeout=2)
        try:
            connection.request("POST",path,body=json.dumps(payload),headers={"Authorization":"Bearer "+bearer,"Content-Type":"application/json"})
            response=connection.getresponse()
            return response.status,json.loads(response.read())
        finally: connection.close()
    body={"route_id":"telegram","account_id":account,"event":{"event_type":"new_message","cursor":"001","message":{"id":17,"peer_id":88,"message":"synthetic fixture","date":"2024-01-02T03:04:05+00:00","outgoing":False,"sender_id":88}}}
    try:
        status,receipt=call("/v1/messages",body)
        assert status==202 and receipt["accepted"] is True and receipt["cursor"]=="001"
        status,replay=call("/v1/messages",body)
        assert status==202 and replay["accepted"] is False
        for path,payload,bearer in [
            ("/v1/messages",{**body,"account_id":"telegram:foreign"},"synthetic-inbound-token"),
            ("/v1/messages",{**body,"route_id":"foreign"},"synthetic-inbound-token"),
            ("/v1/messages",body,"synthetic-invalid-token"),
            ("/v1/messages/prepare",body,"synthetic-inbound-token"),
        ]:
            assert call(path,payload,bearer)[0] in (401,403,404)
        assert store._connection.execute("SELECT COUNT(*) FROM messages").fetchone()[0]==1
    finally:
        server.shutdown();thread.join();server.server_close();store.close()
