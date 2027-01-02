"""Actual legacy Xiva wire and read-only identity/history boundary."""
from pathlib import Path
import asyncio,json,sys
from types import SimpleNamespace
import pytest
from universal_userio.yandex import client
ROOT=Path(__file__).resolve().parents[1]
def test_actual_xiva_read_only_subscription_and_identity(monkeypatch):
    creds={"uid":"123","guid":"fixture-guid","cookies":{"fixture":"synthetic"}}
    sent=[]
    class Context:
        def __init__(self,obj):self.obj=obj
        async def __aenter__(self):return self.obj
        async def __aexit__(self,*args):pass
    class Wire:
        def __init__(self,foreign=False):
            self.frames=[SimpleNamespace(type=1,data='{"operation":"subscribed"}')]
            self.foreign=foreign
        async def receive(self,timeout):return self.frames.pop(0)
        async def send_bytes(self,data):
            kind,header,body=client.decode(data);sent.append((header[1],header[2],body))
            assert kind==1 and len(body.pop("RequestId"))==32
            if header[2]=="whoami":
                result={"UserInfo":{"Uid":"124" if self.foreign else "123","Guid":"fixture-guid"}}
            elif header[2]=="history":result={"Chats":[{"ChatId":"fixture-peer","Messages":[]}]}
            else:raise AssertionError("unexpected mutation")
            self.frames.append(SimpleNamespace(type=2,data=client.packet(header[1],header[2],result)))
    class Http:
        def __init__(self,wire):self.wire=wire
        def ws_connect(self,url,**kwargs):
            assert url.startswith("wss://push.yandex.ru/v2/subscribe/websocket?")
            assert kwargs["max_msg_size"]==4*1024*1024
            return Context(self.wire)
    def install(wire):
        def session(**kw):
            assert kw["headers"]=={"Cookie":"fixture=synthetic","Origin":"https://telemost.yandex.ru"}
            return Context(Http(wire))
        monkeypatch.setitem(sys.modules,"aiohttp",SimpleNamespace(ClientTimeout=lambda **kw:kw,ClientSession=session,WSMsgType=SimpleNamespace(TEXT=1,BINARY=2)))
    install(Wire())
    result=asyncio.run(client.history(creds,chat_id="fixture-peer",before=987,limit=20))
    assert result=={"user":{"Uid":"123","Guid":"fixture-guid"},"chats":[{"ChatId":"fixture-peer","Messages":[]}]}
    assert sent==[(1,"whoami",{}),(2,"history",{"ChatId":"fixture-peer","Limit":20,"MaxTimestamp":987,"ChatDataFilter":{}})]
    sent.clear();install(Wire(foreign=True))
    with pytest.raises(PermissionError):asyncio.run(client.history(creds))
    assert sent==[(1,"whoami",{})]
    source=ROOT/"rust/userio-yandex-adapter/src/lib.rs"
    assert source.exists() and "read_history" in source.read_text()

def test_actual_yandex_registered_owner_local_route_and_fixed_cookie(monkeypatch,tmp_path):
    from universal_userio.yandex import sync
    from universal_userio.account_connections import ConnectorSecrets
    from universal_userio.service import UserIOService
    from universal_userio.store import SQLiteUserIOStore
    store=SQLiteUserIOStore(tmp_path/"fictional-yandex.db");svc=UserIOService(store,None,None)
    owner=store.default_user_id
    credentials={"uid":"123","guid":"fixture-guid","cookies":{"fixture":"synthetic"}}
    def read(record,**kw):
        assert record==credentials and kw=={"limit":1}
        return {"user":{"Uid":"123","Guid":"fixture-guid","DisplayName":"Fixture"},"chats":[]}
    monkeypatch.setattr(sync,"read",read)
    vault=ConnectorSecrets(tmp_path/"fixture-vault")
    try:
        account,record=sync.connect(svc,user_id=owner,credentials=credentials,vault=vault)
        assert account=="yandex:123"
        row=next(a for a in store.accounts(user_id=owner) if a["id"]==account)
        assert row["provider"]=="yandex" and row["enabled"] and "read" in row["capabilities"]
        assert vault.load(row["credential_ref"],user_id=owner,provider="yandex")==record
        with pytest.raises(PermissionError):vault.load(row["credential_ref"],user_id="foreign-owner",provider="yandex")
        assert sync._read_command("1","foreign.invalid","fixture-python")==["fixture-python","-m","universal_userio.yandex.client"]
        with pytest.raises(RuntimeError):sync._read_command("0","foreign.invalid","fixture-python")
        assert "ssh" in sync._read_command("0","192.168.2.5","fixture-python")
        source=ROOT/"rust/userio-read-store/src/configured_yandex_connected_source.rs"
        assert source.exists() and "ProtectedVault" in source.read_text() and "RetainedCaSource" in source.read_text()
    finally:store.close()

def test_actual_yandex_catalog_text_and_initial_backfill_boundary(monkeypatch,tmp_path):
    from universal_userio.yandex import sync
    from universal_userio.service import UserIOService
    from universal_userio.store import SQLiteUserIOStore
    store=SQLiteUserIOStore(tmp_path/"fictional-yandex-catalog.db");svc=UserIOService(store,None,None)
    owner=store.default_user_id
    account={"account_id":"yandex:123","user_id":owner,"uid":"123","guid":"fixture-self"}
    store.register_account(account_id=account["account_id"],provider="yandex",display_name="fixture",can_read=True,can_reply=True,credential_ref="connector:"+"a"*48,user_id=owner)
    def entry(stamp,sender,text):
        return {"ServerMessage":{"ServerMessageInfo":{"Timestamp":stamp,"From":{"Guid":sender,"DisplayName":"Fixture Author"}},"ClientMessage":{"Plain":{"Text":{"MessageText":text}}}}}
    catalog={"ChatId":"0/0/fixture-room","ChatInfo":{"Name":"Fixture Group"},"Messages":[entry(1700000000000010,"fixture-self","answer"),entry(1700000000000009,"fixture-other","hello"),entry(1700000000000008,"fixture-other","")]}
    def read(record,**kw):
        assert record==account
        if not kw:return {"user":{"Uid":"123","Guid":"fixture-self"},"chats":[catalog]}
        assert kw=={"chat_id":"0/0/fixture-room","before":1700000000000008,"limit":50}
        assert store.user_preference("yandex:backfill:yandex:123:0/0/fixture-room",user_id=owner)=="1700000000000008"
        assert store.user_preference("yandex:sync-ready:yandex:123",user_id=owner) is None
        assert [tuple(r) for r in store._connection.execute("SELECT source,message_id,sender,direction,body FROM messages ORDER BY message_id")]==[
          ("yandex","yandex:123|0/0/fixture-room:1700000000000009","fixture-other","incoming","hello"),
          ("yandex","yandex:123|0/0/fixture-room:1700000000000010","fixture-self","outgoing","answer")]
        return {"user":{"Uid":"123","Guid":"fixture-self"},"chats":[]}
    monkeypatch.setattr(sync,"read",read)
    try:
        assert sync.poll(svc,account)["initial_history"]
        assert store.user_preference("yandex:backfill:yandex:123:0/0/fixture-room",user_id=owner)=="done"
        assert store.user_preference("yandex:sync-ready:yandex:123",user_id=owner)=="true"
        source=(ROOT/"rust/userio-read-store/src/configured_yandex_catalog.rs").read_text()
        cursor=(ROOT/"rust/userio-read-store/src/configured_inbound_cursor.rs").read_text()
        assert "stage_selected_catalog" in source and "verify_committed" in source and "SelectedPageCursor::YandexCatalog" in cursor
    finally:store.close()

DELIVERY_FIXTURE = Path(__file__).resolve().parents[1] / "rust/userio-yandex-adapter/tests/fixtures/yandex_delivery_readback.json"
DELIVERY_DATA = json.loads(DELIVERY_FIXTURE.read_text())


@pytest.mark.parametrize("case", DELIVERY_DATA["cases"], ids=lambda case: case["name"])
def test_legacy_delivery_history_witness(monkeypatch, case):
    expected = DELIVERY_DATA["expected"]
    creds = {"uid": "123", "guid": expected["own_guid"], "cookies": {"fixture": "synthetic"}}
    sent = []

    class Context:
        def __init__(self, value):
            self.value = value
        async def __aenter__(self):
            return self.value
        async def __aexit__(self, *_args):
            pass

    class Wire:
        def __init__(self):
            self.frames = [SimpleNamespace(type=1, data='{"operation":"subscribed"}')]
        async def receive(self, timeout):
            assert timeout == 8
            return self.frames.pop(0)
        async def send_bytes(self, data):
            kind, header, body = client.decode(data)
            assert kind == 1 and len(body.pop("RequestId")) == 32
            sent.append((header[1], header[2], body))
            if header[2] == "whoami":
                result = {"UserInfo": {"Uid": "123", "Guid": expected["own_guid"]}}
            elif header[2] == "push":
                result = case["ack"]
            elif header[2] == "history":
                result = case["page"]
            else:
                raise AssertionError("unexpected wire operation")
            self.frames.append(SimpleNamespace(type=2, data=client.packet(header[1], header[2], result)))

    class Http:
        def ws_connect(self, url, **kwargs):
            assert url.startswith("wss://push.yandex.ru/v2/subscribe/websocket?")
            assert kwargs["max_msg_size"] == 4 * 1024 * 1024
            return Context(Wire())

    monkeypatch.setitem(sys.modules, "aiohttp", SimpleNamespace(
        ClientTimeout=lambda **kwargs: kwargs,
        ClientSession=lambda **kwargs: Context(Http()),
        WSMsgType=SimpleNamespace(TEXT=1, BINARY=2),
    ))

    def run():
        return asyncio.run(client.history(creds, operation="send", chat_id=expected["chat_id"],
                                           text=expected["text"], payload_id=expected["payload_id"]))
    if case["accepted"]:
        assert run() == {"receipt": str(case["ack"]["MessageInfo"]["TimestampMcs"]), "chat": case["page"]["Chats"][0]}
    else:
        with pytest.raises(RuntimeError, match="readback unavailable" if case["ack_ok"] else "send result unknown"):
            run()
    assert [operation for _, operation, _ in sent] == (["whoami", "push", "history"] if case["ack_ok"] else ["whoami", "push"])
    if case["ack_ok"]:
        assert sent[-1] == (3, "history", {"ChatId": expected["chat_id"], "MaxTimestamp": case["ack"]["MessageInfo"]["TimestampMcs"] + 1,
                                             "Limit": 1, "ChatDataFilter": {}})
