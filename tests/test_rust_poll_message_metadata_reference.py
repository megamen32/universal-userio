"""Actual legacy attachment metadata, Telegram author and opted-out media.

Synthetic in-memory store only. No configured provider, file or audio bytes.
Task association deliberately no-effect, with explicit absence.
"""
import json
from pathlib import Path
from types import SimpleNamespace
from universal_userio.adapters import TelegramChannelAdapter
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.store import SQLiteUserIOStore
from test_poll_observation_sql_fixture import seed, SCOPE

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "rust/userio-read-store/tests/fixtures"


def reference():
    store = SQLiteUserIOStore(":memory:")
    db = store._connection
    scope = {**SCOPE,"peer_id":"synthetic-group"}
    try:
        seed(db,scope)
        db.execute("""UPDATE messages SET sender='fixture',body='body',direction='incoming',
                   provider_read=0,provider_reply_to='',provider_thread_id=''
                   WHERE user_id=? AND message_id=?""",(scope["user_id"],scope["message_id"]))
        db.executescript((FIXTURES / "poll_message_metadata_rows.sql").read_text())
        db.commit()
        db.execute("PRAGMA query_only=ON")
        db.execute("BEGIN")
        record = store.message(scope["message_id"],source="telegram",user_id=scope["user_id"])
        adapter = SimpleNamespace(_store=store,_user_id=scope["user_id"],
                    _promote_group_author=TelegramChannelAdapter._promote_group_author)
        record = TelegramChannelAdapter._promote_author(adapter,record,{"peer_id":scope["peer_id"],"account_ref":scope["account_ref"]})
        def absence(**kwargs):
            assert kwargs == dict(conversation_id=scope["conversation_id"],message_id=scope["message_id"],user_id=scope["user_id"])
            return None
        surface=SimpleNamespace(_store=store,_service=SimpleNamespace(task_reply_association_for_message=absence))
        surface._attach_task_reply_associations=UserIOMcpSurface._attach_task_reply_associations.__get__(surface)
        result=UserIOMcpSurface._include_read_media(surface,{"ok":True,"message":record},
                arguments={"include_images":False},principal=SimpleNamespace(user_id=scope["user_id"]))
        db.commit()
        return result
    finally:
        store.close()


def test_exact_author_metadata_order_and_media_opt_out():
    result=reference()
    assert result==json.loads((FIXTURES / "poll_message_metadata.json").read_text())
    assert [a["idx"] for a in result["message"]["attachments"]]==[0,2,5]
    assert [a["attachment_idx"] for a in result["media_delivery"]]==[5,2]
    assert result["message"]["author"]=={"id":"42","name":"Fixture Author"}
    assert "poll" not in result["message"] and "_mcp_content_blocks" not in result
