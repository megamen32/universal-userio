"""Exact legacy Telegram task metadata from fictional owned SQLite only."""
from types import SimpleNamespace
import pytest
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore
from test_poll_observation_sql_fixture import seed, SCOPE


def insert(db, table, **row):
    db.execute(f"INSERT INTO {table} ({','.join(row)}) VALUES ({','.join('?' for _ in row)})",tuple(row.values()))


@pytest.mark.parametrize("matching",[True,False])
def test_actual_scope_lookup_and_unavailable_telegram_receipt_never_link(matching):
    store=SQLiteUserIOStore(":memory:")
    db=store._connection
    scope={**SCOPE,"peer_id":"synthetic-group"}
    user=scope["user_id"]
    account=scope["account_ref"]
    conversation=scope["conversation_id"]
    try:
        seed(db,scope)
        db.commit()
        service=SimpleNamespace(_store=store)
        def read():
            db.execute("PRAGMA query_only=ON")
            db.execute("BEGIN")
            try:
                return UserIOService.task_reply_association_for_message(service,
                    conversation_id=conversation,message_id=scope["message_id"],user_id=user)
            finally:
                db.commit()
                db.execute("PRAGMA query_only=OFF")
        assert read() is None
        db.execute("UPDATE messages SET provider_reply_to='parent' WHERE user_id=?",(user,))
        db.commit()
        orphan={"status":"denied","reason":"orphan_reply_target"}
        assert read()==orphan
        identity=dict(user_id=user,id="identity",task_id="task",actor_id="actor",project_id="project",
            catalog_namespace="namespace",catalog_record_id="catalog",catalog_contact_id="contact",
            provider="telegram",account_ref=account,peer_id=scope["peer_id"],peer_kind="group",
            endpoint_id="endpoint",conversation_id=conversation,created_at=1)
        insert(db,"task_contact_identity_bindings",**identity,identity_hash="identity-hash")
        qualification={**identity,"id":"qualification"}
        insert(db,"task_contact_qualifications",**qualification,catalog_revision="revision",
            contact_version="version",identity_binding_id="identity",binding_hash="bind-hash",expires_at=100)
        insert(db,"task_mandates",user_id=user,id="mandate",issuer_user_id=user,task_id="task",actor_id="actor",
            account_ref=account if matching else "other",channel="telegram",recipient_ids_json="[]",purpose="fixture",max_sends=1,
            version=1,policy_hash="hash",created_at=1,expires_at=100)
        insert(db,"task_mandate_operations",user_id=user,mandate_id="mandate",operation_id="operation",
            mandate_version=1,operation_hash="op-hash",operation_json="{}",status="fixture",created_at=1)
        insert(db,"drafts",user_id=user,id="draft",conversation_id=conversation,body="fixture",status="proposed",created_at=1)
        insert(db,"task_mandate_draft_claims",user_id=user,draft_id="draft",mandate_id="mandate",operation_id="operation",
            qualification_id="qualification",operation_hash="op-hash",binding_hash="bind-hash",created_at=1)
        db.commit()
        expected={"status":"unresolved","reason":"no_exact_replied_to_operation"} if matching else orphan
        assert read()==expected
    finally:
        store.close()
