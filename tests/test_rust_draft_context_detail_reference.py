"""Actual local saved draft context and current/stale metadata, fictional only."""
import json
from test_rust_draft_detail_history_reference import reference,FIXTURES,OWNER

FIXTURE=FIXTURES/"draft_context_detail.json"


def stored_context(*,stale=False):
    captured={}
    def augment(store,db):
        for user,mid,body,at in [(OWNER,"anchor","текст anchor 🧪",100.25),(OWNER,"latest","latest",101.0),
                                ("foreign","foreign","foreign text",500.0)]:
            db.execute("""INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,direction,received_at)
                         VALUES (?,'telegram',?,'chat','fixture',?,'incoming',?)""",(user,mid,body,at))
        saved=store.reply_context_snapshot("chat",source="telegram",message_id="anchor",user_id=OWNER)
        captured["saved"]=saved
        db.execute("INSERT INTO draft_context_snapshots VALUES (?,'draft','chat',?)",(OWNER,json.dumps(saved,ensure_ascii=False)))
        if stale:
            # Same timestamp, later rowid changes the current latest context.
            db.execute("""INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,direction,received_at)
                         VALUES (?,'telegram','newer','chat','fixture','newer','incoming',101.0)""",(OWNER,))
    record=reference(augment=augment)
    return dict(saved=captured["saved"],reply_to=record["reply_to"],context_status=record["context_status"])


def test_current_and_stale_exact_legacy_context_metadata():
    current=stored_context()
    stale=stored_context(stale=True)
    assert current["saved"]==stale["saved"]
    assert current["context_status"]=="current" and stale["context_status"]=="stale"
    assert current["reply_to"]==stale["reply_to"]
    assert {"current":current,"stale":stale}==json.loads(FIXTURE.read_text())
