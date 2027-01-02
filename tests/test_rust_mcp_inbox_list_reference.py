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


def fixture(*, scope_fixture=False, max_fixture=False, mutation=None, attachment_hashes=None):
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
    if max_fixture:
        store._connection.executescript((FIXTURES/"mcp_inbox_max_association.sql").read_text())
    if mutation:
        changes = {
            "hash": "UPDATE task_mandate_operations SET operation_json='{}' WHERE user_id='a'",
            "mirror": "UPDATE messages SET body='changed' WHERE user_id='a' AND message_id='max:fixture|200:92001'",
            "version": "UPDATE task_mandates SET version=3 WHERE user_id='a' AND id='m-max'",
            "binding": "UPDATE task_contact_qualifications SET binding_hash='wrong' WHERE user_id='a' AND id='q-max'",
            "duplicate": "INSERT INTO task_mandate_operations SELECT * FROM task_mandate_operations WHERE user_id='a' AND mandate_id='m-max'",
            "operation": (FIXTURES/"mcp_inbox_max_operation_mismatch.sql").read_text(),
        }
        store._connection.executescript("PRAGMA query_only=OFF; "+changes[mutation]+"; PRAGMA query_only=ON;")
    if attachment_hashes is not None:
        # Construct only the actual normalized legacy operation and update its
        # exact persisted claim hash. Synthetic metadata, no attachment reads.
        import hashlib
        from universal_userio.task_mandates import TaskMandates
        row=store._connection.execute("SELECT operation_json,mandate_version FROM task_mandate_operations WHERE user_id='a' AND mandate_id='m-max'").fetchone()
        normalized=json.loads(row["operation_json"])
        raw={k:v for k,v in normalized.items() if k not in {"mandate_version","content_sha256","attachment_sha256"}}
        raw["body"]=store._connection.execute("SELECT body FROM drafts WHERE user_id='a' AND id='draft-max'").fetchone()[0]
        raw["attachments"]=attachment_hashes
        operation=TaskMandates._normalize_operation(raw,row["mandate_version"])
        encoded=json.dumps(operation,ensure_ascii=False,sort_keys=True,separators=(",",":"),allow_nan=False)
        digest=hashlib.sha256(encoded.encode()).hexdigest()
        store._connection.execute("PRAGMA query_only=OFF")
        store._connection.execute("UPDATE task_mandate_operations SET operation_json=?,operation_hash=? WHERE user_id='a' AND mandate_id='m-max'",(encoded,digest))
        store._connection.execute("UPDATE task_mandate_draft_claims SET operation_hash=? WHERE user_id='a' AND mandate_id='m-max'",(digest,))
        store._connection.commit()
        store._connection.execute("PRAGMA query_only=ON")
    store.capability_enabled=lambda capability, **kw: capability=="read" and kw.get("user_id")=="a"
    return store


def reference(arguments, *, scope_fixture=False, max_fixture=False, mutation=None, compact=False, attachment_hashes=None):
    # The private Rust page is the full body, not the public compact transport.
    # None deliberately exercises the transport's actual default.
    transport = {} if compact is None else {"compact": compact}
    store=fixture(scope_fixture=scope_fixture,max_fixture=max_fixture,mutation=mutation,attachment_hashes=attachment_hashes)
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
                "params":{"name":"userio.inbox.list_new","arguments":arguments}},principal=surface._principal,**transport)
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


def test_public_default_compaction_preserves_inbox_ids_and_associations():
    from universal_userio.mcp_compaction import compact_tool_result

    cases = (
        ("mcp_inbox_list.json", {}),
        ("mcp_inbox_nonmax_association.json", {"scope_fixture": True}),
        ("mcp_inbox_max_association.json", {"max_fixture": True}),
    )
    for file, options in cases:
        case = json.loads((FIXTURES / file).read_text())[0]
        if "mutation" in case:
            options = {**options, "mutation": case["mutation"]}
        full = reference(case["arguments"], **options)
        assert full == case["legacy"]
        wire = reference(case["arguments"], compact=None, **options)
        assert wire["normalized"] == full["normalized"]
        assert wire["body"] == compact_tool_result("userio.inbox.list_new", full["body"])
        rows, compacted = full["body"]["messages"], wire["body"]["messages"]
        assert [(row["message_id"], row["conversation_id"]) for row in compacted] == [
            (row["message_id"], row["conversation_id"]) for row in rows]
        common = wire["body"].get("messages_common", {})
        if file == "mcp_inbox_list.json":
            assert len(rows) >= 3 and common["sender"] == rows[0]["sender"]
        for row, short in zip(rows, compacted):
            expanded = {**common, **short}
            for field in ("body", "received_at", "sender", "source", "identity_id",
                          "task_reply_association"):
                if field in row and row[field] not in (None, "", [], {}):
                    assert expanded[field] == row[field]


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

def test_actual_max_exact_stored_receipt_and_negative_decoys():
    cases=json.loads((FIXTURES/"mcp_inbox_max_association.json").read_text())
    for case in cases:
        assert reference(case["arguments"],max_fixture=True,mutation=case["mutation"])==case["legacy"]
        assert observed_selection(case["legacy"]["normalized"])==case["selection"]
    linked=cases[0]["legacy"]["body"]["messages"][0]["task_reply_association"]
    assert linked=={"status":"linked","reason":"exact_replied_to_operation","task_id":"task-max",
        "operation_id":"fixture-operation-0001","contact_id":"contact-max","source_namespace":"namespace-max",
        "source_id":"source-max","provider_message_id":"92001"}
    source=(SOURCE.parent/"mcp_inbox_max_association.rs").read_text()
    assert "RECEIPTS_SQL" in source and "Sha256" in source
    assert "delivery_state='delivered'" in source and "LIMIT 2" in source


def test_actual_max_receipt_sql_owner_version_hash_and_mirror_evidence():
    import re
    import hashlib
    source=(SOURCE.parent/"mcp_inbox_max_association.rs").read_text()
    sql=re.search(r'const RECEIPTS_SQL:\s*&str\s*=\s*\"(.*?)\";',source,re.S).group(1)
    for mutation, count in [(None,1),("hash",1),("mirror",1),("version",0),("binding",0),("duplicate",2),("operation",1)]:
        store=fixture(max_fixture=True,mutation=mutation)
        try:
            rows=store._connection.execute(sql,("a","max-chat","92001","max:fixture")).fetchall()
            assert len(rows)==count
            assert store._connection.execute(sql,("a","max-chat","92001","max:other")).fetchall()==[]
            assert store._connection.execute(sql,("a","max-chat","wrong","max:fixture")).fetchall()==[]
            if mutation is None:
                row=rows[0]
                canonical=json.dumps(json.loads(row["operation_json"]),ensure_ascii=False,sort_keys=True,separators=(",",":"),allow_nan=False)
                assert canonical==row["operation_json"]
                assert hashlib.sha256(canonical.encode()).hexdigest()==row["operation_hash"]
                assert row["claim_hash"]==row["operation_hash"]
                assert row["claim_binding_hash"]==row["binding_hash"]
                assert row["task_id"]=="task-max" and row["actor_id"]=="actor-max"
                mirror=store.message("max:fixture|200:92001",source="max",user_id="a")
                assert mirror["direction"]=="outgoing" and mirror["body"]==row["body"]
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

def test_native_primary_transport_dispatches_exact_bounded_no_reply_inbox():
    source=(SOURCE.parent/"primary_mcp_admission.rs").read_text()
    assert 'Some("userio.inbox.list_new")' in source
    assert 'Self::StoredInbox => "userio.inbox.list_new"' in source
    assert "owner_primary_mcp_inbox_in_snapshot(" in (SOURCE.parent/"primary_mcp_read_body.rs").read_text()
    post=source.split("match (tool, arguments.as_object())",1)[1].split("if !inbound",1)[0]
    assert "PrimaryReadTool::StoredInbox" in post
    body=SOURCE.read_text().split("fn owner_primary_mcp_inbox_in_snapshot",1)[1]
    assert "PrivateInboxPage::PendingAssociation" in body
    assert "inspect_core_read_schema()" in body

def test_primary_nonmax_reply_validates_same_snapshot_scope_schema():
    source=(SOURCE.parent/"mcp_inbox_nonmax_association.rs").read_text()
    assert "resolve_verified_reply" in source
    assert "validate_task_reply_scope_read_snapshot" in source
    assert "validate_draft_read_snapshot" in source
    body=SOURCE.read_text().split("fn owner_primary_mcp_inbox_in_snapshot",1)[1]
    assert "nonmax_association::resolve_verified_reply" in body

def test_verified_nonmax_fixture_uses_exact_legacy_schema_and_owner_scope_sql():
    import re
    import sqlite3
    base=(SOURCE.parent.parent/"tests/fixtures")
    ddl=(base/"mcp_inbox_verified_reply_schema.sql").read_text()
    legacy=(ROOT/"src/universal_userio/store.py").read_text()
    for statement in re.findall(r"CREATE (?:TABLE|INDEX) IF NOT EXISTS .*?;",ddl,re.S):
        assert statement in legacy
    db=sqlite3.connect(":memory:")
    db.execute("PRAGMA foreign_keys=ON")
    for table in json.loads((base/"core_read_schema.json").read_text()):
        db.execute(table["ddl"])
    db.executescript(ddl)
    raw=(SOURCE.parent/"native_raw_configured_transport_tests/inbox.rs").read_text().split("fn actual_primary_inbox_nonmax_reply_requires_exact_current_task_scope_schema",1)[1]
    sql=re.search(r'db\.execute_batch\("(INSERT INTO conversations.*?)"\)',raw,re.S).group(1)
    db.executescript(sql)
    resolver=(SOURCE.parent/"mcp_inbox_nonmax_association.rs").read_text()
    scoped=re.search(r'const TASK_SCOPES_SQL: &str =\s*"(.*?)";',resolver,re.S).group(1)
    assert len(db.execute(scoped,("fictional-other-owner","scoped","telegram:10","telegram")).fetchall())==1
    assert not db.execute(scoped,("fictional-other-owner","orphan","telegram:10","telegram")).fetchall()
    assert len(db.execute(scoped,("fictional-configured-owner","orphan","telegram:10","telegram")).fetchall())==1

def test_primary_max_reply_uses_same_snapshot_schema_and_exact_link_resolver():
    source=(SOURCE.parent/"mcp_inbox_nonmax_association.rs").read_text()
    assert "resolve_verified_reply" in source
    assert "validate_task_reply_scope_read_snapshot" in source
    assert "validate_draft_read_snapshot" in source
    body=SOURCE.read_text().split("fn owner_primary_mcp_inbox_in_snapshot",1)[1]
    assert "nonmax_association::resolve_verified_reply" in body
    assert "PrivateInboxPage::PendingAssociation" in body

def test_exact_legacy_max_receipt_link_on_full_native_scope_fixture():
    store=SQLiteUserIOStore.__new__(SQLiteUserIOStore)
    store._lock=RLock()
    store._in_memory=True
    store._core_read_evaluator=None
    db=store._connection=sqlite3.connect(":memory:")
    db.row_factory=sqlite3.Row
    try:
        db.execute("PRAGMA foreign_keys=ON")
        for table in json.loads((FIXTURES/"core_read_schema.json").read_text()):
            db.execute(table["ddl"])
        db.executescript((FIXTURES/"mcp_inbox_verified_reply_schema.sql").read_text())
        db.executescript((FIXTURES/"mcp_inbox_verified_max_rows.sql").read_text())
        # Legacy message() hydrates attachments even though the receipt
        # comparison uses only body/direction/conversation. No rows needed.
        import re
        legacy=(ROOT/"src/universal_userio/store.py").read_text()
        attachment_ddl=re.search(r"CREATE TABLE IF NOT EXISTS message_attachments\b.*?;",legacy,re.S).group(0)
        db.executescript(attachment_ddl)
        service=UserIOService.__new__(UserIOService)
        service._store=store
        owner="fictional-other-owner"
        expected={"status":"linked","reason":"exact_replied_to_operation","task_id":"task-max",
                  "operation_id":"fixture-operation-0001","contact_id":"contact-max","source_namespace":"namespace-max",
                  "source_id":"source-max","provider_message_id":"92001"}
        result=service.task_reply_association_for_message(conversation_id="max-chat",message_id="max:fixture|200:92002",user_id=owner)
        assert result==expected
        db.execute("UPDATE messages SET body='mismatched mirror' WHERE user_id=? AND message_id='max:fixture|200:92001'",(owner,))
        result=service.task_reply_association_for_message(conversation_id="max-chat",message_id="max:fixture|200:92002",user_id=owner)
        assert result["status"]!="linked"
        # The real legacy outgoing mirror body is truncated to 65536
        # codepoints. A longer otherwise canonical receipt cannot link.
        import hashlib
        long_body="я"*65537
        operation=json.loads(db.execute("SELECT operation_json FROM task_mandate_operations WHERE user_id=?",(owner,)).fetchone()[0])
        operation["content_sha256"]=hashlib.sha256(long_body.encode()).hexdigest()
        canonical=json.dumps(operation,sort_keys=True,ensure_ascii=False,separators=(",",":"))
        digest=hashlib.sha256(canonical.encode()).hexdigest()
        db.execute("UPDATE task_mandate_operations SET operation_json=?, operation_hash=? WHERE user_id=?",(canonical,digest,owner))
        db.execute("UPDATE task_mandate_draft_claims SET operation_hash=? WHERE user_id=?",(digest,owner))
        db.execute("UPDATE drafts SET body=? WHERE user_id=?",(long_body,owner))
        db.execute("UPDATE messages SET body=? WHERE user_id=? AND message_id='max:fixture|200:92001'",(long_body,owner))
        assert service.task_reply_association_for_message(conversation_id="max-chat",message_id="max:fixture|200:92002",user_id=owner)["status"]!="linked"
        max_source=(SOURCE.parent/"mcp_inbox_max_association.rs").read_text()
        assert "receipt.body.chars().take(65_537).count() > 65_536" in max_source
    finally:
        db.close()

def test_exact_legacy_unread_resource_and_native_retained_dispatch():
    store=fixture()
    service=UserIOService.__new__(UserIOService)
    service._store=store
    surface=UserIOMcpSurface(store,service,principal=UserPrincipal("a","fixture","owner",read_only=True))
    try:
        # Legacy resource read has no task association contract unlike
        # tools/call; no resolver may be invoked here.
        with patch.object(service,"task_reply_association_for_message",side_effect=AssertionError("resource must not resolve")):
            reply=surface.read_resource("userio://inbox/unread",principal=surface._principal)
        content=reply["contents"][0]
        assert content["uri"]=="userio://inbox/unread" and content["mimeType"]=="application/json"
        assert json.loads(content["text"])=={"messages":store.new_messages(limit=100,user_id="a")}
    finally:
        store._connection.close()
    src=(SOURCE.parent/"primary_mcp_admission.rs").read_text()
    assert "UnreadResource" in src and "userio://inbox/unread" in src
    assert "owner_primary_mcp_unread_resource_in_snapshot(" in (SOURCE.parent/"primary_mcp_read_body.rs").read_text()
    assert '"contents"' in src and 'read capability disabled' in src

def test_actual_max_attachment_receipt_metadata_reference():
    import pytest
    from universal_userio.task_mandates import TaskMandateError
    args={"channel":"max","limit":1}
    baseline=reference(args,max_fixture=True)
    assert baseline["body"]["messages"][0]["task_reply_association"]["status"]=="linked"
    for hashes in (["1"*64],["2"*64]*8):
        assert reference(args,max_fixture=True,attachment_hashes=hashes)==baseline
    for hashes in (["A"*64],["not-a-hash"],["3"*64]*9,[123]):
        with pytest.raises(TaskMandateError):
            fixture(max_fixture=True,attachment_hashes=hashes)
