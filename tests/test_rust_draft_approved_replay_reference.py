"""Existing approved replay presentation, no claim effect or send.

Fictional actual schema rows; no-write claim observation only. The actual
service replay branch returns before provider preparation.
"""
import ast
import json
from pathlib import Path
from types import SimpleNamespace
from universal_userio.contracts import ReplyDraft
from universal_userio.mcp_dispatch import UserIOToolDispatcher
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

ROOT=Path(__file__).resolve().parents[1]
FIXTURE=ROOT/"rust/userio-read-store/tests/fixtures/draft_approved_replay.json"
OWNER="fictional-owner"


def reference(source,draft_id,chat,receipt):
    store=SQLiteUserIOStore(":memory:")
    db=store._connection
    try:
        db.execute("""INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id)
                   VALUES (?,?,?,?,?,'fixture',123,'fixture-account','fixture-peer')""",(OWNER,chat,chat,"fixture-route",source))
        db.execute("""INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at,approved_at,outbox_receipt,delivery_state,delivery_attempt_generation)
                   VALUES (?,?,?,'reviewed','approved',122,123,?,'delivered',3)""",(OWNER,draft_id,chat,receipt))
        db.commit()
        db.execute("PRAGMA query_only=ON")
        db.execute("BEGIN")
        def conversation(id,*,user_id):
            row=db.execute("SELECT id,source,route_id,account_ref,peer_id FROM conversations WHERE user_id=? AND id=?",(user_id,id)).fetchone()
            return dict(row) if row is not None else None
        fake=SimpleNamespace(_user=store._user,_connection=db,_lock=store._lock,
            draft=store.draft,conversation=conversation,draft_media_ids=store.draft_media_ids,_table_exists=store._table_exists,
            send_enabled=lambda **kwargs:True)
        fake._draft_attachment_snapshot=SQLiteUserIOStore._draft_attachment_snapshot.__get__(fake)
        fake.draft_attachment_snapshot=SQLiteUserIOStore.draft_attachment_snapshot.__get__(fake)
        state=store.draft_delivery_state(draft_id,user_id=OWNER)
        assert state["status"]=="approved" and state["receipt"]==receipt and state["generation"]==3
        claims=[]
        def committed_read(id,*,user_id,expected_snapshot,schedule_date,retry_worker):
            assert id==draft_id and user_id==OWNER and schedule_date is None and retry_worker is None
            if expected_snapshot is not None:
                assert expected_snapshot==dict(expected_text="reviewed",expected_chat_id=chat,expected_attachments=[])
                assert fake.draft_attachment_snapshot(id,user_id=user_id)==[]
            claims.append(id)
            return store.draft(id,user_id=user_id)
        fake.claim_draft_send=committed_read
        service=SimpleNamespace(_store=fake)
        service.approve=UserIOService.approve.__get__(service)
        dispatcher=SimpleNamespace(_store=fake,_service=service,_required=UserIOToolDispatcher._required,
            _snapshot=UserIOToolDispatcher._snapshot,_draft=UserIOToolDispatcher._draft,_delivery_note=UserIOToolDispatcher._delivery_note)
        result=UserIOToolDispatcher._approve(dispatcher,dict(draft_id=draft_id,confirm=True,expected_text="reviewed",
                expected_chat_id=chat,expected_attachments=[]),SimpleNamespace(user_id=OWNER))
        assert result["replay"] and claims==[draft_id]
        replay=service.approve(draft_id,user_id=OWNER)
        assert replay==ReplyDraft(draft_id,chat,"reviewed","approved",receipt,replayed=True)
        assert len(claims)==2
        # Run the actual legacy HTTP branch on the already observed replay
        # result. No service effect: this recorder does not call approve.
        tree=ast.parse((ROOT/"src/universal_userio/http_api.py").read_text())
        branch,=[node for node in ast.walk(tree) if isinstance(node,ast.If)
            and ast.unparse(node.test)=="path.startswith('/v1/drafts/') and path.endswith('/approve')"]
        wrapper=ast.FunctionDef(name="route",args=ast.arguments(posonlyargs=[],args=[],kwonlyargs=[],
            kw_defaults=[],defaults=[]),body=[branch],decorator_list=[])
        replies=[]
        context=dict(path=f"/v1/drafts/{draft_id}/approve",user_id=OWNER,
            self=SimpleNamespace(_reply=lambda status,payload: replies.append((status,payload))),
            service=SimpleNamespace(approve=lambda id,*,user_id: replay))
        exec(compile(ast.fix_missing_locations(ast.Module(body=[wrapper],type_ignores=[])), "<existing HTTP replay>", "exec"),context)
        context["route"]()
        assert replies[0][0]==202
        db.commit()
        return result,replies[0][1]
    finally:
        store.close()


def references():
    telegram,http=reference("telegram","fixture-draft","fixture-chat","fixture-receipt")
    gmail,_=reference("gmail:fixture-account","fixture-gmail-draft","fixture-gmail-chat",
                     "himalaya:fixture-account:fixture-gmail-draft:fixture-message:saved")
    return dict(telegram=telegram,http=http,gmail=gmail)


def test_exact_existing_replay_metadata_and_no_provider_call():
    result=references()
    assert result==json.loads(FIXTURE.read_text())
    assert result["telegram"]["retry_allowed"] is False
    assert result["gmail"]["delivery_confirmed"] is False
    assert result["gmail"]["delivery_status"]=="smtp_accepted"


def test_actual_store_state_and_owner_receipt_do_not_infer_match():
    store=SQLiteUserIOStore(":memory:")
    db=store._connection
    try:
        for owner in (OWNER,"foreign-owner"):
            db.execute("""INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at,outbox_receipt,delivery_state,delivery_attempt_generation)
                       VALUES (?,'same-id','fixture-chat','reviewed',?,122,?,?,3)""",
                       (owner,"delivery_unknown" if owner==OWNER else "approved",
                        None if owner==OWNER else "fictional-foreign-receipt",
                        "unknown" if owner==OWNER else "delivered"))
        db.commit()
        db.execute("PRAGMA query_only=ON")
        db.execute("BEGIN")
        own=store.draft_delivery_state("same-id",user_id=OWNER)
        other=store.draft_delivery_state("same-id",user_id="foreign-owner")
        assert own["status"]=="delivery_unknown" and own["receipt"]==""
        assert other["status"]=="approved" and other["receipt"]=="fictional-foreign-receipt"
        db.commit()
    finally:
        store.close()
