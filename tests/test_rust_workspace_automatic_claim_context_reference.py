from pathlib import Path
import sqlite3

RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_selected_full_body_lookup_exact_owner_message_and_anchor():
    db=sqlite3.connect(":memory:")
    db.executescript("CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,body TEXT,received_at REAL,deleted_at REAL);INSERT INTO messages VALUES('owner','max','x','c','first body',10,NULL),('owner','max','y','c','late old row',20,NULL),('owner','max','z','c','anchor',15,NULL),('foreign','max','x','c','private',10,NULL),('owner','max','d','c','deleted',11,12);")
    body=(RUST/"workspace_claim_context_body.sql").read_text()
    assert db.execute(body,("owner","c",1,"max","x")).fetchone()==("first body",)
    assert db.execute(body,("foreign","c",1,"max","x")).fetchone() is None
    assert db.execute(body,("owner","c",5,"max","d")).fetchone() is None
    fence=(RUST/"workspace_claim_context_summary_fence.sql").read_text()
    assert db.execute(fence,("owner","c",1,3)).fetchone()==(0,)
    assert db.execute(fence,("owner","c",2,3)).fetchone()==(1,)
    assert db.execute(fence,("foreign","c",4,4)).fetchone()==(0,)

def test_full_context_uses_existing_native_body_budget_and_owner_policy():
    source=(RUST/"workspace_automatic_claim_context.rs").read_text()
    assert "read_descriptor_snapshot(" in source and "project_context_budget(" in source
    assert "read_owner_context_policy(" in source and "stage_selected_summary_maintenance(" in source
    assert "batch_messages" in source and "recent_context" in source and "cached_summary" in source
    assert "workspace_claim_context_body.sql" in source
