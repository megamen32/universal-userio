"""Actual legacy prepare_manual_message and add_draft in owned fictional SQLite."""
from pathlib import Path
import sqlite3
from threading import RLock
from types import SimpleNamespace
import pytest
from universal_userio.contracts import ReplyDraft
from universal_userio.draft_status import manual_draft_id
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

ROOT = Path(__file__).resolve().parents[1]
SQL = ROOT / "rust/userio-read-store/tests/fixtures/draft_prepare_storage.sql"
OWNER = "fictional-owner"
REQUEST = "fictional-request"
ID = manual_draft_id(OWNER, REQUEST)


def build(db):
    db.row_factory = sqlite3.Row
    db.executescript(SQL.read_text())
    def owner(user):
        assert user == OWNER
        return user
    def resolve(cid, *, user_id):
        owner(user_id)
        assert cid in ("alias", "fixture-chat")
        return "fixture-chat"
    def conversation(cid, *, user_id):
        row = db.execute("SELECT id,account_ref,source FROM conversations WHERE user_id=? AND id=?",
                         (owner(user_id), cid)).fetchone()
        return dict(row) if row else None
    store = SimpleNamespace(_user=owner, _connection=db, _lock=RLock(),
                            resolve_conversation_id=resolve, conversation=conversation)
    for name in ("draft", "draft_media_ids", "add_draft"):
        setattr(store, name, getattr(SQLiteUserIOStore, name).__get__(store))
    service = SimpleNamespace(_store=store, _manual_send_lock=RLock(),
                              draft_upload_factories={}, telegram_outbox=None)
    service._persist_reply_draft = UserIOService._persist_reply_draft.__get__(service)
    return lambda: UserIOService.prepare_manual_message(service, "alias", body="  fictional text ",
                    request_id=REQUEST, user_id=OWNER, notify=False)


def test_actual_insert_retry_conflict_and_foreign():
    with sqlite3.connect(":memory:") as db:
        prepare = build(db)
        db.execute("INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at) VALUES ('foreign',?,'other','foreign body','approved',1)", (ID,))
        db.commit()
        assert prepare() == ReplyDraft(ID, "fixture-chat", "fictional text", "proposed")
        assert prepare() == ReplyDraft(ID, "fixture-chat", "fictional text", "proposed")
        assert db.execute("SELECT count(*) FROM drafts").fetchone()[0] == 2
        db.execute("UPDATE drafts SET body='original' WHERE user_id=?", (OWNER,))
        db.commit()
        with pytest.raises(ValueError, match="Этот запрос уже относится к другому сообщению"):
            prepare()
        assert db.execute("SELECT body FROM drafts WHERE user_id=?", (OWNER,)).fetchone()[0] == "original"
        db.execute("UPDATE drafts SET body='fictional text',status='approved' WHERE user_id=?", (OWNER,))
        db.commit()
        # The Rust narrowed fixture refuses this outcome; legacy preserves
        # and returns the previous record without another write.
        assert prepare().status == "approved"
        assert db.execute("SELECT body FROM drafts WHERE user_id='foreign'").fetchone()[0] == "foreign body"


def test_actual_commit_failure_never_returns_new_draft():
    with sqlite3.connect(":memory:") as db:
        prepare = build(db)
        db.executescript("""CREATE TABLE parent(id INTEGER PRIMARY KEY);
        CREATE TABLE deferred(child INTEGER REFERENCES parent(id) DEFERRABLE INITIALLY DEFERRED);
        CREATE TRIGGER fail_commit AFTER INSERT ON drafts BEGIN INSERT INTO deferred VALUES (1); END;""")
        with pytest.raises(sqlite3.IntegrityError):
            prepare()
        assert db.execute("SELECT count(*) FROM drafts").fetchone()[0] == 0
