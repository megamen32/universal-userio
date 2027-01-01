from universal_userio.store import SQLiteUserIOStore


def test_read_answer_indexes_are_available_after_store_init(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "read-plan.sqlite")
    try:
        names = {row[0] for row in store._connection.execute("SELECT name FROM sqlite_master WHERE type='index'")}
        assert "messages_text_coverage_idx" in names
        # The existing conversation-time and UNIQUE document-rowid indexes already
        # serve the two lookup plans. A second index wastes writes and space.
        assert "messages_conversation_deleted_idx" not in names
        assert "search_documents_message_rowid" not in names
        coverage = store._connection.execute(
            "EXPLAIN QUERY PLAN SELECT COUNT(*) FROM messages WHERE user_id=? "
            "AND deleted_at IS NULL AND length(trim(coalesce(body,'')))>0",
            (store._user(None),),
        ).fetchone()[3]
        assert "messages_text_coverage_idx" in coverage
    finally:
        store.close()


def test_baseline_copy_excludes_candidate_index_without_changing_rows(tmp_path, monkeypatch):
    import shutil
    import sqlite3
    from pathlib import Path
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[1] / "scripts"))
    from read_bench_fixture import MARKER, prepare_baseline

    candidate = tmp_path / "candidate.sqlite"
    with sqlite3.connect(candidate) as db:
        db.executescript("""
            CREATE TABLE settings(key TEXT,value TEXT);
            CREATE TABLE messages(user_id TEXT,body TEXT);
            INSERT INTO messages VALUES ('synthetic','fixture');
            CREATE INDEX messages_text_coverage_idx ON messages(user_id);
            CREATE INDEX keep_idx ON messages(body);
        """)
    unmarked = tmp_path / "unmarked.sqlite"
    shutil.copyfile(candidate, unmarked)
    with sqlite3.connect(candidate) as db:
        db.execute("INSERT INTO settings VALUES (?, '1')", (MARKER,))
    baseline = tmp_path / "before.sqlite"
    shutil.copyfile(candidate, baseline)
    prepare_baseline(baseline)
    with sqlite3.connect(baseline) as db:
        assert db.execute("SELECT * FROM messages").fetchall() == [('synthetic','fixture')]
        assert {row[1] for row in db.execute("PRAGMA index_list(messages)")} == {"keep_idx"}
    import pytest
    with pytest.raises(ValueError, match="marked synthetic"):
        prepare_baseline(unmarked)
    for untouched in (candidate, unmarked):
        with sqlite3.connect(untouched) as db:
            assert "messages_text_coverage_idx" in {row[1] for row in db.execute("PRAGMA index_list(messages)")}


def test_freshness_plan_uses_actual_account_scoped_store_query(tmp_path, monkeypatch, capsys):
    from pathlib import Path
    from universal_userio.contracts import InboxMessage, ConversationPolicy
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[1] / "scripts"))
    from explain_read_repairs import main

    path = tmp_path / "freshness.sqlite"
    store = SQLiteUserIOStore(path)
    user = store._user(None)
    for n, account in enumerate(("sms:fixture-a", "sms:fixture-b"), 1):
        store.ingest(InboxMessage("sms", f"fixture-{n}", f"peer-{n}", "fixture", n),
                     conversation_id=f"fixture-chat-{n}", policy=ConversationPolicy("fixture"),
                     account_ref=account, user_id=user)
    traced = []
    store._connection.set_trace_callback(traced.append)
    assert store.latest_message_at("sms", user_id=user, account_ref="sms:fixture-a") == 1
    store._connection.set_trace_callback(None)
    actual = next(x for x in traced if "MAX(m.received_at)" in x)
    expected = [row[3] for row in store._connection.execute("EXPLAIN QUERY PLAN " + actual)]
    store.close()
    main(str(path))
    output = capsys.readouterr().out.split("account freshness\n", 1)[1]
    assert all(entry in output for entry in expected)
    assert any("c " in entry for entry in expected)
