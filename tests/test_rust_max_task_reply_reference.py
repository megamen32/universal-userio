"""Exact legacy MAX read-only association with fictional historical rows.

No real credential, task, provider, send, approval or authorization.
"""
import hashlib
import json
from types import SimpleNamespace
import pytest
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore
from test_rust_poll_task_association_reference import insert
from test_poll_observation_sql_fixture import seed, SCOPE


def reference(row_owner,two,mirror,valid_hash,project=None,task_id="task"):
    store=SQLiteUserIOStore(":memory:")
    db=store._connection
    scope={**SCOPE,"user_id":"fixture-owner","channel":"max","message_id":"fixture-in",
           "conversation_id":"fixture-chat","account_ref":"max:fixture","peer_id":"peer"}
    account=scope["account_ref"]
    conversation=scope["conversation_id"]
    body="fictional outgoing body"
    def sha(v):return hashlib.sha256(v.encode()).hexdigest()
    try:
        seed(db,scope)
        db.execute("UPDATE messages SET provider_reply_to='99' WHERE user_id=?",(scope["user_id"],))
        if mirror:
            insert(db,"messages",user_id=scope["user_id"],source="max",message_id="max:fixture|peer:99",
                   conversation_id=conversation,sender="fixture",body=body,direction="outgoing",received_at=122)
        identity=dict(user_id=row_owner,id="identity",task_id=task_id,actor_id="actor",project_id="project",
            catalog_namespace="namespace",catalog_record_id="catalog",catalog_contact_id="contact",
            provider="max",account_ref=account,peer_id="peer",peer_kind="group",
            endpoint_id="endpoint",conversation_id=conversation,created_at=1)
        insert(db,"task_contact_identity_bindings",**identity,identity_hash="identity-hash")
        insert(db,"task_contact_qualifications",**{**identity,"id":"qualification"},catalog_revision="revision",
            contact_version="version",identity_binding_id="identity",binding_hash="binding",expires_at=100)
        insert(db,"task_mandates",user_id=row_owner,id="mandate",issuer_user_id=row_owner,task_id=task_id,actor_id="actor",
            account_ref=account,channel="max",recipient_ids_json="[]",purpose="fixture",max_sends=1,
            version=1,policy_hash="hash",created_at=1,expires_at=100)
        operation=dict(task_id=task_id,actor_id="actor",account_ref=account,channel="max",conversation_id=conversation,
            recipient_id="peer",qualification_id="qualification",catalog_binding_hash="binding",
            mandate_version=1,content_sha256=sha(body))
        raw=json.dumps(operation,ensure_ascii=False,sort_keys=True,separators=(",",":"))
        for suffix in (("one","two") if two else ("one",)):
            op="op-"+suffix
            draft="draft-"+suffix
            insert(db,"task_mandate_operations",user_id=row_owner,mandate_id="mandate",operation_id=op,
                mandate_version=1,operation_hash=sha(raw) if valid_hash else 'incorrect',operation_json=raw,status="reserved",created_at=1)
            insert(db,"drafts",user_id=row_owner,id=draft,conversation_id=conversation,body=body,
                status="approved",delivery_state="delivered",outbox_receipt="99",created_at=1)
            insert(db,"task_mandate_draft_claims",user_id=row_owner,draft_id=draft,mandate_id="mandate",operation_id=op,
                qualification_id="qualification",operation_hash=sha(raw) if valid_hash else 'incorrect',binding_hash="binding",created_at=1)
        db.commit()
        if project is not None:
            return project(store,db,scope)
        db.execute("PRAGMA query_only=ON")
        db.execute("BEGIN")
        actual=UserIOService.task_reply_association_for_message(SimpleNamespace(_store=store),
            conversation_id=conversation,message_id=scope["message_id"],user_id=scope["user_id"])
        db.commit()
        return actual
    finally:
        store.close()


@pytest.mark.parametrize("row_owner,two,mirror,valid_hash,expected",[
    ("fixture-owner",False,True,True,{"status":"linked","reason":"exact_replied_to_operation",
        "task_id":"task","operation_id":"op-one","contact_id":"contact","source_namespace":"namespace",
        "source_id":"catalog","provider_message_id":"99"}),
    ("fixture-owner",True,True,True,{"status":"unresolved","reason":"multiple_exact_operation_receipts"}),
    ("foreign-owner",False,True,True,{"status":"denied","reason":"orphan_reply_target"}),
    ("fixture-owner",False,False,True,{"status":"unresolved","reason":"no_exact_replied_to_operation"}),
    ("fixture-owner",False,True,False,{"status":"unresolved","reason":"no_exact_replied_to_operation"}),
])
def test_actual_max_scope_and_receipt_lookup(row_owner,two,mirror,valid_hash,expected):
    assert reference(row_owner,two,mirror,valid_hash)==expected


def test_hash_consistent_whitespace_only_task_id_is_not_linked():
    # Seed this fictional historical record before the real immutable-policy
    # trigger could prevent editing it; no trigger or validation is disabled.
    # CPython str.strip treats U+001C as whitespace; Rust trim alone does not.
    assert reference("fixture-owner", False, True, True, task_id="\x1c") == {
        "status": "denied", "reason": "operation_receipt_scope_invalid"
    }
