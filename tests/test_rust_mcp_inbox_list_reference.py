"""Actual legacy primary MCP inbox, fictional read-only DB, no provider."""
import json
import sqlite3
import os
from pathlib import Path
from threading import RLock
from unittest.mock import patch
from universal_userio.contracts import UserPrincipal
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.mcp_transport import json_rpc_response
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

ROOT=Path(__file__).resolve().parents[1]
FIXTURES=ROOT/"rust/userio-read-store/tests/fixtures"
SOURCE=ROOT/"rust/userio-read-store/src/mcp_inbox_list.rs"


def fixture(*, scope_fixture=False):
    store=SQLiteUserIOStore.__new__(SQLiteUserIOStore)
    store._lock=RLock()
    store._in_memory=True
    store._core_read_evaluator=None
    store._connection=sqlite3.connect(":memory:")
    store._connection.row_factory=sqlite3.Row
    for name in ("mcp_channels_list.sql","mcp_inbox_list.sql"):
        store._connection.executescript((FIXTURES/name).read_text())
    if scope_fixture:
        store._connection.executescript((FIXTURES/"mcp_inbox_nonmax_association.sql").read_text())
    store.capability_enabled=lambda capability, **kw: capability=="read" and kw.get("user_id")=="a"
    return store


def reference(arguments, *, scope_fixture=False):
    store=fixture(scope_fixture=scope_fixture)
    service=UserIOService.__new__(UserIOService)
    service._store=store
    surface=UserIOMcpSurface(store,service,principal=UserPrincipal("a","fixture","owner",read_only=True))
    original=surface.dispatch
    observed=[]
    def capture(name,args,**kw):
        if name=="tools/call": observed.append(args["arguments"])
        return original(name,args,**kw)
    try:
        with patch.dict(os.environ,{},clear=True),patch.object(surface,"dispatch",side_effect=capture):
            reply=json_rpc_response(surface,{"jsonrpc":"2.0","id":1,"method":"tools/call",
                "params":{"name":"userio.inbox.list_new","arguments":arguments}},principal=surface._principal)
        return {"normalized":observed[0] if observed else None,"body":reply["result"]["structuredContent"]}
    finally:
        store._connection.close()


def observed_selection(normalized):
    return {"source":UserIOMcpSurface._optional(normalized,"channel"),
            "limit":int(normalized.get("limit",50)),
            "ignored":sorted(UserIOMcpSurface._ignored_chats(normalized))}


def test_exact_primary_inbox_legacy_receipts_and_unread_order():
    for case in json.loads((FIXTURES/"mcp_inbox_list.json").read_text()):
        assert reference(case["arguments"])==case["legacy"]
        if "selection" in case:
            assert observed_selection(case["legacy"]["normalized"])==case["selection"]
    source=SOURCE.read_text()
    assert "project_private_mcp_inbox" in source and "provider_reply_to" in source
    assert "AdmittedOwner::from_admission" not in source.split("#[cfg(test)]",1)[0]
    assert "PendingAssociation" in source


def test_actual_inbox_association_gate_and_post_page_ignored():
    result=reference({"channel":"telegram","limit":1})["body"]
    assert result["messages"][0]["message_id"]=="reply-positive"
    assert result["messages"][0]["task_reply_association"]=={"status":"denied","reason":"orphan_reply_target"}
    assert reference({"channel":"telegram","limit":1,"ignored_chats":["t-new"]})["body"]=={"ok":True,"messages":[]}
    result=reference({"channel":"mail","limit":1})["body"]
    assert result["messages"][0]["task_reply_association"]=={"status":"denied","reason":"canonical_message_ambiguous"}
    result=reference({"channel":"telegram","ignored_chats":["t-new"]})["body"]
    assert [row["message_id"] for row in result["messages"]]==["t5","t1"]
    assert all("task_reply_association" not in row for row in result["messages"])


def test_native_bounded_canonical_lookup_sql_on_owned_fixture():
    import re
    store=fixture()
    try:
        # Run the actual Rust SQL text, not an approximated Python equivalent.
        sql=re.search(r'db\s*\.prepare\(\"(WITH requested\(slot,message_id,source\).*?)\"\)',SOURCE.read_text(),re.S).group(1)
        db=store._connection
        locators=[]
        for source,mid,provider in [("telegram","reply-positive","telegram"),("mail","duplicate","mail"),("gmail:fixture","duplicate","gmail:fixture"),("telegram","t5","telegram")]:
            row=db.execute("SELECT rowid FROM messages WHERE user_id='a' AND source=? AND message_id=?",(source,mid)).fetchone()
            locators.append([row[0],mid,provider])
        actual={row[0]:json.loads(row[1]) for row in db.execute(sql,("a",json.dumps(locators)))}
        assert len(actual[locators[0][0]])==1 and actual[locators[0][0]][0][3]=="native-1"
        assert len(actual[locators[1][0]])==2
        assert len(actual[locators[2][0]])==1
        assert len(actual[locators[3][0]])==1 and actual[locators[3][0]][0][3] is None
        assert all(len(rows)<=2 for rows in actual.values())
    finally:
        store._connection.close()


def test_native_unread_selection_sql_matches_actual_legacy_store():
    import re
    store=fixture()
    try:
        template=re.search(r'format!\(\"(SELECT m\.rowid,m\.source.*?)\"\)',SOURCE.read_text(),re.S).group(1)
        fields=("source","message_id","sender","body","received_at","conversation_id","identity_id")
        for source in (None,"telegram","mail","matrix","sms"):
            for limit in (0,1,50):
                filter_sql,values=store._source_filter(source)
                native=store._connection.execute(template.replace("{filter}",filter_sql),["a",*values,limit]).fetchall()
                actual=[dict(zip(fields,tuple(row)[1:8])) for row in native]
                assert actual==store.new_messages(source=source,limit=limit,user_id="a")
    finally:
        store._connection.close()

def test_actual_nonmax_association_scope_is_observed_not_guessed():
    cases=json.loads((FIXTURES/"mcp_inbox_nonmax_association.json").read_text())
    for case in cases:
        assert reference(case["arguments"],scope_fixture=True)==case["legacy"]
        assert observed_selection(case["legacy"]["normalized"])==case["selection"]
    expected={row["message_id"]:row["task_reply_association"] for row in cases[0]["legacy"]["body"]["messages"] if "task_reply_association" in row}
    assert expected=={"reply-positive":{"status":"denied","reason":"orphan_reply_target"},
        "scoped-reply":{"status":"unresolved","reason":"no_exact_replied_to_operation"}}
    source=(SOURCE.parent/"mcp_inbox_nonmax_association.rs").read_text()
    assert "read_task_scopes" in source and "provider == \"max\"" in source
    assert "SELECT DISTINCT" in source and "LIMIT 101" in source


def test_actual_native_task_scope_sql_reads_only_exact_owner_binding():
    import re
    store=fixture(scope_fixture=True)
    try:
        source=(SOURCE.parent/"mcp_inbox_nonmax_association.rs").read_text()
        sql=re.search(r'const TASK_SCOPES_SQL:\s*&str\s*=\s*\"(.*?)\";',source,re.S).group(1)
        db=store._connection
        assert db.execute(sql,("a","t-new","telegram:11","telegram")).fetchall()==[]
        actual=db.execute(sql,("a","saved","telegram:10","telegram")).fetchall()
        assert len(actual)==1 and actual[0][0]=="task-a"
        assert db.execute(sql,("a","saved","telegram:11","telegram")).fetchall()==[]
        assert db.execute(sql,("a","saved","telegram:10","matrix")).fetchall()==[]
        assert db.execute(sql,("b","saved","telegram:10","telegram")).fetchall()==[]
    finally:
        store._connection.close()

def test_inbox_requires_actual_readonly_or_test_only_query_only_before_rows():
    store = fixture()
    try:
        assert store._connection.execute("PRAGMA query_only").fetchone()[0] == 1
        store._connection.execute("PRAGMA query_only=OFF")
        assert store._connection.execute("PRAGMA query_only").fetchone()[0] == 0
    finally:
        store._connection.close()
    body = SOURCE.read_text().split("fn project_private_mcp_inbox", 1)[1]
    assert body.index("verified.read") < body.index('is_readonly("main")')
    assert body.index('is_readonly("main")') < body.index("unchecked_transaction()")
    assert body.index("#[cfg(test)]") < body.index('"PRAGMA query_only"') < body.index("unchecked_transaction()")
    assert body.index("if !readonly") < body.index("unchecked_transaction()") < body.index("unread_rows(")
