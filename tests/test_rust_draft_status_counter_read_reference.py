"""Existing counter-read after synthetic observed owner expiry, no DB effect."""
import ast
import json
from pathlib import Path
from types import SimpleNamespace
import pytest
from universal_userio.draft_status import read_draft_status,manual_draft_id
from universal_userio.store import SQLiteUserIOStore

ROOT=Path(__file__).resolve().parents[1]
FIXTURE=ROOT/"rust/userio-read-store/tests/fixtures/draft_status_counter_read.json"
OWNER="fictional-owner"
REQUEST="fictional-request"

@pytest.fixture
def store():
    actual=SQLiteUserIOStore(":memory:")
    db=actual._connection
    try:
        for user,chat,account in [(OWNER,"canonical","account"),(OWNER,"other","account"),("foreign","canonical","foreign-account")]:
            db.execute("""INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id)
                VALUES (?,?,?,'route','fixture','fixture',1,?,'peer')""",(user,chat,chat,account))
        db.executemany("INSERT INTO phone_conversation_aliases VALUES (?,?,?)",[(OWNER,"alias","canonical"),("foreign","alias","other")])
        db.executemany("""INSERT INTO drafts(user_id,id,conversation_id,body,status,outbox_receipt,created_at,media_ids)
            VALUES (?,?,?,?,?,?,1,?)""",[
            (OWNER,"draft","canonical","fictional body","delivery_unknown",None,'["direct"]'),
            (OWNER,"wrong-chat","other","unrelated","approved","unrelated-receipt","[]"),
            ("foreign","missing","canonical","foreign body","approved","foreign-receipt","[]"),
            (OWNER,manual_draft_id(OWNER,REQUEST),"canonical","fictional sent","approved","fixture-receipt","[]")])
        db.executescript("""CREATE TABLE IF NOT EXISTS vk_web_files(user_id TEXT NOT NULL,draft_id TEXT NOT NULL,upload_id TEXT NOT NULL,native_ref TEXT NOT NULL DEFAULT '',PRIMARY KEY(user_id,draft_id));
        CREATE TABLE IF NOT EXISTS max_web_files(user_id TEXT NOT NULL,draft_id TEXT NOT NULL,upload_id TEXT NOT NULL,native_attachment TEXT NOT NULL DEFAULT '',PRIMARY KEY(user_id,draft_id));
        INSERT INTO vk_web_files(user_id,draft_id,upload_id) VALUES ('fictional-owner','draft','vk'),('foreign','draft','unrelated');
        INSERT INTO max_web_files(user_id,draft_id,upload_id) VALUES ('fictional-owner','draft','max');""")
        db.commit()
        db.execute("PRAGMA query_only=ON")
        db.execute("BEGIN")
        # Existing conversation() includes expiry. This fixture explicitly
        # substitutes the already-observed existing identity after expiry,
        # not a claim that the legacy full conversation method is read-only.
        wrapper=SimpleNamespace(_lock=actual._lock,_connection=db,conversation=actual.conversation_identity,
            draft=actual.draft,draft_media_ids=actual.draft_media_ids,_table_exists=actual._table_exists,
            capability_enabled=lambda name,**kw:name=="send")
        yield wrapper
        db.commit()
    finally:
        actual.close()


def principal(**kwargs):
    return SimpleNamespace(**{**dict(user_id=OWNER,read_only=False,meeting_recorder=False,
        messenger_grants=None,messenger_accounts=None,hidden_chats=()),**kwargs})


def http(store,query,p):
    tree=ast.parse((ROOT/"src/universal_userio/http_api.py").read_text())
    branch,=[node for node in ast.walk(tree) if isinstance(node,ast.If)
             and ast.unparse(node.test)=="path == '/v1/drafts/status'"]
    wrapper=ast.FunctionDef(name="route",args=ast.arguments(posonlyargs=[],args=[],kwonlyargs=[],
        kw_defaults=[],defaults=[]),body=[branch],decorator_list=[])
    replies=[]
    scope=dict(__name__="universal_userio.http_api",__package__="universal_userio",path="/v1/drafts/status",query=query,principal=p,service=SimpleNamespace(_store=store),
               self=SimpleNamespace(_reply=lambda *a: replies.append(a)))
    exec(compile(ast.fix_missing_locations(ast.Module(body=[wrapper],type_ignores=[])), "<existing HTTP counter-read>", "exec"),scope)
    scope["route"]()
    return replies[0]


def test_actual_present_unknown_and_absent_counter_read(store):
    unknown=read_draft_status(store,principal(),dict(conversation_id="alias",draft_id="draft"))
    approved=read_draft_status(store,principal(),dict(conversation_id="alias",request_id=REQUEST))
    assert {"present":unknown,"approved":approved}==json.loads(FIXTURE.read_text())
    assert unknown["draft"]["receipt"] is None and unknown["draft"]["status"]=="delivery_unknown"
    assert "sent" not in unknown["draft"]
    assert approved["draft"]["receipt"]=="fixture-receipt"
    assert read_draft_status(store,principal(),dict(conversation_id="alias",draft_id="missing"))=={"ok":True,"draft":{"state":"absent"}}
    assert read_draft_status(store,principal(),dict(conversation_id="alias",draft_id="wrong-chat"))=={"ok":False,"error":"draft_not_found"}


def test_actual_query_and_scope_gate_order(store):
    p=principal(read_only=True)
    assert read_draft_status(store,p,{"invalid":1})["error"]=="read_only_token"
    assert read_draft_status(store,principal(),{"invalid":1})["error"]=="invalid_draft_status_arguments"
    assert http(store,{"conversation_id":["alias","canonical"],"draft_id":["draft"]},p)==(400,{"error":"invalid_draft_status_query"})
    scoped=principal(messenger_grants=[dict(account_ref="account",chats=[dict(conversation_id="canonical",access="read_write")],access="read")])
    assert http(store,{"conversation_id":["alias"],"draft_id":["missing"]},scoped)==(200,{"state":"absent"},{"Cache-Control":"no-store"})
    denied=principal(messenger_grants=[dict(account_ref="account",chats=[dict(conversation_id="canonical",access="read")],access="read")])
    assert http(store,{"conversation_id":["alias"],"draft_id":["missing"]},denied)==(409,{"ok":False,"error":"draft_scope_denied"},{"Cache-Control":"no-store"})
