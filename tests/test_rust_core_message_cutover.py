"""Actual stored Messenger/search paths share one explicitly selected pure binder."""
import json
from pathlib import Path
import sys
from types import SimpleNamespace
from dataclasses import replace

import pytest

from universal_userio.contracts import InboxMessage
from universal_userio.contact_keys import peer_conversation_key
from universal_userio.limits import Limits
from universal_userio.rust_core_binding import CoreBindingError
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.mcp_dispatch import UserIOToolDispatcher
from universal_userio.messenger import Messenger
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore
from universal_userio.source_projection import canonical_author,canonical_source

ROWS=json.loads((Path(__file__).resolve().parents[1]/"rust/userio-core/tests/fixtures/source_projection_v1.json").read_text())
ENV="USERIO_CORE_READ_VALIDATION"
PEER_ROWS=json.loads((Path(__file__).resolve().parents[1]/"rust/userio-core/tests/fixtures/peer_identity_v1.json").read_text())

def response(req,result):
    return json.dumps({"version":1,"request_id":req["request_id"],"ok":True,"result":result}).encode()

def fixture_peer_response(req):
    # Existing projection tests seed one known Telegram source before exercising
    # a deliberately failing or restricted projection evaluator.
    assert req["input"] == {"source":"telegram","account_ref":"telegram:900000103",
        "peer_id":"-10042","sender":"stored counterpart","sender_folded":"stored counterpart",
        "telegram_numeric_peer":True,"native_sms":False}
    return response(req,{"conversation_key":"telegram:telegram:900000103:-10042"})

def fixture_limits_response(req):
    # Semantic search now resolves the selected owner's limits through the
    # same binder. These fixtures exercise default settings only; preserve
    # the separate message-projection witness and its failure assertions.
    assert req["input"] == {"saved":{},"environment":{}}
    defaults=Limits()
    return response(req,{"limits":{name:hex(getattr(defaults,name)) for name in defaults.__dataclass_fields__}})

@pytest.mark.parametrize("row",ROWS,ids=lambda row:str(row["id"]))
def test_exact_projection_reference_via_selected_binding(row):
    seen=[]
    def evaluate(raw):
        req=json.loads(raw)
        kind=req["operation"].removeprefix("message.project_")
        assert kind in ("author","source")
        assert req["input"] == {kind:row[kind],"routing":row["lexemes"]}
        seen.append(kind)
        return response(req,row[f"expected_{kind}"])
    assert canonical_author(**row["author"],routing=row["routing"],evaluator=evaluate)==row["expected_author"]
    assert canonical_source(**row["source"],routing=row["routing"],evaluator=evaluate)==row["expected_source"]
    assert seen==["author","source"]

def service_fixture(tmp_path,monkeypatch,mode,evaluate=None):
    monkeypatch.setenv(ENV,mode)
    monkeypatch.setenv("USERIO_CONNECTORS_V1","[]")
    for key in ("MAX_MCP_FILE_BYTES","USERIO_STT_MAX_RESPONSE_BYTES","USERIO_OCR_MAX_INPUT_BYTES",
                "USERIO_OCR_MAX_DIMENSION","USERIO_OCR_MAX_ALLOC_BYTES","USERIO_OCR_MAX_OUTPUT_CHARS",
                "USERIO_STT_DEADLINE_SECONDS","USERIO_EMBEDDING_DEADLINE_SECONDS"):
        monkeypatch.delenv(key,raising=False)
    if evaluate is not None:
        monkeypatch.setitem(sys.modules,"_userio_core",SimpleNamespace(evaluate=evaluate))
    store=SQLiteUserIOStore(tmp_path/f"{mode}.sqlite3")
    service=UserIOService(store,object(),object())
    account="telegram:900000103"
    store.register_account(account_id=account,provider="telegram",display_name="Fixture",
                           can_read=True,can_reply=True,credential_ref="relay:existing")
    source=InboxMessage("telegram","-10042:77","stored counterpart","real source",10,
         peer_id="-10042",conversation_kind="group",attachments=({"kind":"telegram_routing",
         "provider_ref":json.dumps({"author_id":"42","author_name":"Автор","reply_to_msg_id":76,
                                    "reply_to_top_id":70,"author_is_bot":False})},))
    cid,_=service.receive(source,route_id="telegram",account_ref=account)
    return store,service,account,cid,account+"|-10042:77"

def call_read(fixture,kind,principal=None):
    store,service,account,cid,mid=fixture
    principal=principal or store.owner()
    api=UserIOMcpSurface(store,service) if kind=="legacy" else UserIOToolDispatcher(store,service)
    return api.dispatch("userio.messenger.history",{"account_ref":account,"conversation_id":cid},principal=principal)

def call_search(fixture,kind,principal=None):
    store,service,account,cid,mid=fixture
    principal=principal or store.owner()
    api=UserIOMcpSurface(store,service) if kind=="legacy" else UserIOToolDispatcher(store,service)
    return api.dispatch("userio.channels.search",{"message_id":mid,"scope":"message","account_ref":account},principal=principal)

def test_runtime_projection_same_binding_and_permissions(tmp_path,monkeypatch):
    legacy=service_fixture(tmp_path,monkeypatch,"python")
    seen=[]
    limit_calls=[]
    def evaluate(raw):
        req=json.loads(raw)
        if req["operation"]=="peer.conversation_key":
            return fixture_peer_response(req)
        if req["operation"]=="limits.resolve":
            limit_calls.append(req)
            return fixture_limits_response(req)
        kind=req["operation"].removeprefix("message.project_")
        seen.append(req)
        payload=req["input"]
        project=canonical_author if kind=="author" else canonical_source
        return response(req,project(**payload[kind],routing=payload["routing"]))
    native=service_fixture(tmp_path,monkeypatch,"rust",evaluate)
    # Composition is fixed; changing env after construction cannot switch path.
    monkeypatch.setenv(ENV,"python")
    try:
        # IDs are deterministic per DB owner? compare actual projection payload after
        # normalizing only locally generated conversation id for a second fixture.
        for kind in ("modern","legacy"):
            result=call_read(native,kind)
            expected=call_read(legacy,kind)
            assert result["ok"] and expected["ok"]
            msg=result["messages"][0]
            old=expected["messages"][0]
            assert msg["author"]==old["author"] and msg["author"]["is_bot"] is False
            assert msg["source"]=={**old["source"],"conversation_id":msg["source"]["conversation_id"]}
            assert msg["text"]==old["text"]
            hit=call_search(native,kind)
            previous=call_search(legacy,kind)
            assert hit["ok"] and previous["ok"]
            a,b=hit["results"][0],previous["results"][0]
            for key in ("author","direction","provider_message_id","thread_id","reply_to_provider_message_id","snippet"):
                assert a[key]==b[key],key
        assert [req["operation"] for req in seen]==["message.project_author","message.project_source"]*4
        # Foreign scope never returns source projection or invokes provider/binder.
        denied=replace(native[0].owner(),messenger_accounts=("other",),
                       messenger_grants=({"account_ref":"other","access":"read_only","chats":None},))
        n=len(seen)
        n_limits=len(limit_calls)
        assert not call_read(native,"modern",denied)["ok"]
        assert not call_search(native,"modern",denied).get("results")
        assert len(seen)==n
        assert len(limit_calls)==n_limits
    finally:
        legacy[0].close(); native[0].close()

def test_missing_or_failed_native_never_recomputes_projection(tmp_path,monkeypatch):
    monkeypatch.setenv(ENV,"rust")
    monkeypatch.setenv("USERIO_CONNECTORS_V1","[]")
    monkeypatch.setitem(sys.modules,"_userio_core",None)
    store=SQLiteUserIOStore(tmp_path/"missing.sqlite3")
    try:
        with pytest.raises(RuntimeError,match="rust_core_binding_unavailable"):
            UserIOService(store,object(),object())
    finally:
        store.close()
    calls=[]
    def bad(raw):
        req=json.loads(raw)
        if req["operation"]=="peer.conversation_key":
            return fixture_peer_response(req)
        if req["operation"]=="limits.resolve":
            return fixture_limits_response(req)
        calls.append(req)
        raise RuntimeError("PRIVATE")
    native=service_fixture(tmp_path,monkeypatch,"rust",bad)
    try:
        for kind in ("modern","legacy"):
            assert call_read(native,kind)=={"ok":False,"error":"unknown"}
            assert call_search(native,kind)=={"ok":False,"error":"unknown"}
        assert len(calls)==4
        # Approval-source hash remains Python-owned in this read-only phase.
        st,svc,acct,cid,mid=native
        m=Messenger(st,svc,st.owner())
        projected,hash_value=m._binding(m._conversation(acct,cid),mid)
        assert projected["author"]["id"]=="42" and len(hash_value)==64
        assert len(calls)==4
    finally:
        native[0].close()

def test_native_http_search_returns_sanitized_error_without_fallback(tmp_path,monkeypatch):
    import threading
    from http.server import ThreadingHTTPServer
    from urllib.request import Request,urlopen
    from urllib.error import HTTPError
    from universal_userio.http_api import handler
    calls=[]
    failing=False
    def evaluate(raw):
        req=json.loads(raw)
        if req["operation"]=="peer.conversation_key":
            return fixture_peer_response(req)
        if req["operation"]=="limits.resolve":
            return fixture_limits_response(req)
        if req["operation"]=="search.fts_terms":
            assert req["input"]=={"tokens":["real"]}
            return response(req,{"exact":'"real"',"fuzzy":""})
        calls.append(req)
        if failing:
            raise RuntimeError("PRIVATE")
        kind=req["operation"].removeprefix("message.project_")
        payload=req["input"]
        project=canonical_author if kind=="author" else canonical_source
        return response(req,project(**payload[kind],routing=payload["routing"]))
    fixture=service_fixture(tmp_path,monkeypatch,"rust",evaluate)
    store,service,*_=fixture
    server=ThreadingHTTPServer(("127.0.0.1",0),handler(service,token="synthetic-owner"))
    thread=threading.Thread(target=server.serve_forever,daemon=True);thread.start()
    def get():
        req=Request(f"http://127.0.0.1:{server.server_port}/v1/search?q=real&scope=message&mode=text",
                    headers={"Authorization":"Bearer synthetic-owner"})
        try:
            with urlopen(req,timeout=5) as r:
                return r.status,json.load(r)
        except HTTPError as e:
            return e.code,json.load(e)
    try:
        code,result=get()
        assert code==200 and result["results"][0]["author"]["name"]=="Автор"
        assert len(calls)==2
        failing=True
        assert get()==(502,{"error":"unknown"})
        assert len(calls)==3
    finally:
        server.shutdown();server.server_close();thread.join(timeout=5);store.close()

@pytest.mark.parametrize("failure",["foreign_identity","wrong_shape","bad_role","wrong_id"])
def test_malformed_native_projection_rejects_not_falls_back(failure):
    row=ROWS[0]
    def evaluate(raw):
        req=json.loads(raw)
        kind=req["operation"].removeprefix("message.project_")
        result=dict(row[f"expected_{kind}"])
        if failure=="foreign_identity":result["account_ref"]="foreign"
        elif failure=="wrong_shape":result["invocation"]={"mention":1,"reply":False}
        elif failure=="bad_role":result["role"]="whoever"
        elif failure=="wrong_id":req["request_id"]="not-this-request"
        return response(req,result)
    from universal_userio.rust_core_binding import CoreBindingError
    with pytest.raises(CoreBindingError,match="^unknown$"):
        if failure=="bad_role":
            canonical_author(**row["author"],routing=row["routing"],evaluator=evaluate)
        else:
            canonical_source(**row["source"],routing=row["routing"],evaluator=evaluate)

def test_actual_native_projection_cutover_when_explicit_gate(tmp_path,monkeypatch):
    import os
    if os.environ.get("USERIO_TEST_NATIVE_CORE") != "1":
        pytest.skip("native extension build gate not requested")
    import _userio_core
    for row in ROWS:
        assert canonical_author(**row["author"],routing=row["routing"],evaluator=_userio_core.evaluate)==row["expected_author"]
        assert canonical_source(**row["source"],routing=row["routing"],evaluator=_userio_core.evaluate)==row["expected_source"]
    native=service_fixture(tmp_path,monkeypatch,"rust",_userio_core.evaluate)
    try:
        for kind in ("modern","legacy"):
            result=call_read(native,kind)
            assert result["ok"] and result["messages"][0]["author"]["name"]=="Автор"
            hit=call_search(native,kind)
            assert hit["ok"] and hit["results"][0]["author"]["name"]=="Автор"
    finally:
        native[0].close()


def test_peer_identity_goldens_use_existing_native_command():
    for row in PEER_ROWS:
        calls=[]
        def evaluate(raw):
            req=json.loads(raw)
            calls.append(req["operation"])
            assert req["input"]==row["lexemes"]
            return response(req,{"conversation_key":row["expected"]})
        assert peer_conversation_key(**row["raw"],evaluator=evaluate)==row["expected"]
        assert calls==["peer.conversation_key"]


@pytest.mark.parametrize("result",[{}, {"conversation_key":False}, {"conversation_key":""}, {"conversation_key":"ok","extra":1}])
def test_peer_identity_rejects_malformed_selected_result(result):
    with pytest.raises(CoreBindingError,match="^unknown$"):
        peer_conversation_key("telegram","telegram:fixture","-42","Synthetic",
                              evaluator=lambda raw:response(json.loads(raw),result))


def peer_runtime(tmp_path,monkeypatch,evaluate):
    monkeypatch.setenv(ENV,"rust")
    monkeypatch.setenv("USERIO_CONNECTORS_V1","[]")
    monkeypatch.setitem(sys.modules,"_userio_core",SimpleNamespace(evaluate=evaluate))
    store=SQLiteUserIOStore(tmp_path/"peer.sqlite3")
    service=UserIOService(store,object(),object())
    for account in ("telegram:fixture-a","telegram:fixture-b"):
        store.register_account(account_id=account,provider="telegram",display_name="Fixture",
                               can_read=True,can_reply=True,credential_ref="relay:existing")
    return store,service


def peer_message(peer,message_id):
    return InboxMessage("telegram",message_id,"Synthetic counterpart","Synthetic body",10,
                        peer_id=peer,conversation_kind="group")


@pytest.mark.parametrize("actual_native",[False,True])
def test_peer_identity_selected_in_contact_ingress_and_history(tmp_path,monkeypatch,actual_native):
    import os
    if actual_native:
        if os.environ.get("USERIO_TEST_NATIVE_CORE")!="1":
            pytest.skip("native extension build gate not requested")
        import _userio_core
        native=_userio_core.evaluate
        for row in PEER_ROWS:
            assert peer_conversation_key(**row["raw"],evaluator=native)==row["expected"]
    seen=[]
    def evaluate(raw):
        req=json.loads(raw)
        assert req["operation"]=="peer.conversation_key"
        value=req["input"]
        assert value["source"]=="telegram" and value["peer_id"]=="-10042"
        assert value["telegram_numeric_peer"] is True and value["native_sms"] is False
        seen.append(value["account_ref"])
        return native(raw) if actual_native else response(req,{"conversation_key":"telegram:"+value["account_ref"]+":-10042"})
    store,service=peer_runtime(tmp_path,monkeypatch,evaluate)
    a,b="telegram:fixture-a","telegram:fixture-b"
    try:
        first=store.ensure_contact_conversation("telegram","Synthetic counterpart",account_ref=a,peer_id="-10042",conversation_kind="group")
        second=store.ensure_contact_conversation("telegram","Synthetic counterpart",account_ref=b,peer_id="-10042",conversation_kind="group")
        for chat,expected in ((first,"telegram:telegram:fixture-a:-10042"),(second,"telegram:telegram:fixture-b:-10042")):
            assert store._connection.execute("SELECT conversation_key FROM conversations WHERE user_id=? AND id=?",
                                             (store.default_user_id,chat["id"])).fetchone()[0]==expected
        assert first["id"]!=second["id"]
        cid,accepted=service.receive(peer_message("-10042","-10042:1"),route_id="telegram",account_ref=a,passive=True)
        assert accepted and cid==first["id"]
        store.ingest_history_page([peer_message("-10042",a+"|-10042:2")],conversation=first,
                                  user_id=store.default_user_id,account_ref=a)
        assert store.message(a+"|-10042:2",source="telegram")["conversation_id"]==cid
        from universal_userio.inbound_connector import ingest
        entry={"user_id":store.default_user_id,"account_ref":a}
        payload={"route_id":"telegram","account_id":a,"message":{"schema":"universal.inbox.message.v1",
            "source":"telegram","message_id":a+"|-10042:3","sender":"Synthetic counterpart","peer_id":"-10042",
            "body":"Synthetic connector delivery","direction":"incoming","received_at":12}}
        receipt=ingest(service,entry,payload,12)
        assert receipt["accepted"] and receipt["conversation_id"]==cid
        before=list(seen)
        with pytest.raises(PermissionError,match="inbound_scope_denied"):
            ingest(service,entry,{**payload,"account_id":b},13)
        assert seen==before
        other,_=store.create_user("second-owner-fixture","fixture-password-123")
        store.register_account(account_id=a,provider="telegram",display_name="Other fixture",can_read=True,
                               can_reply=True,credential_ref="relay:existing",user_id=other.user_id)
        other_chat=store.ensure_contact_conversation("telegram","Synthetic counterpart",account_ref=a,
                              peer_id="-10042",conversation_kind="group",user_id=other.user_id)
        assert other_chat["id"]!=cid and store.conversation(cid,user_id=other.user_id) is None
        assert seen==[a,b,a,a,a,a,a]
    finally:
        store.close()


def test_peer_identity_failed_binding_never_writes_or_recomputes(tmp_path,monkeypatch):
    fail_after=None
    calls=0
    def evaluate(raw):
        nonlocal calls
        req=json.loads(raw)
        assert req["operation"]=="peer.conversation_key"
        calls+=1
        if fail_after==calls:
            return response({**req,"request_id":"uncorrelated"},{"conversation_key":"foreign"})
        value=req["input"]
        return response(req,{"conversation_key":"telegram:"+value["account_ref"]+":"+value["peer_id"]})
    store,service=peer_runtime(tmp_path,monkeypatch,evaluate)
    account="telegram:fixture-a"
    try:
        chat=store.ensure_contact_conversation("telegram","Synthetic counterpart",account_ref=account,peer_id="-10042",conversation_kind="group")
        def counts():
            return tuple(store._connection.execute("SELECT COUNT(*) FROM "+table).fetchone()[0] for table in ("conversations","messages"))
        before=counts()
        fail_after=calls+1
        with pytest.raises(CoreBindingError,match="^unknown$"):
            store.ensure_contact_conversation("telegram","Synthetic counterpart",account_ref=account,peer_id="-10043")
        assert counts()==before and calls==fail_after
        fail_after=calls+1
        with pytest.raises(CoreBindingError,match="^unknown$"):
            service.receive(peer_message("-10044","-10044:1"),route_id="telegram",account_ref=account,passive=True)
        assert counts()==before and calls==fail_after
        fail_after=calls+2
        with pytest.raises(CoreBindingError,match="^unknown$"):
            store.ingest_history_page([peer_message("-10042",account+"|-10042:2"),peer_message("-10042",account+"|-10042:3")],
                                      conversation=chat,user_id=store.default_user_id,account_ref=account)
        assert counts()==before and calls==fail_after
    finally:
        store.close()
