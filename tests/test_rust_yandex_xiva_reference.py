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
