"""An initialized WAL store need not compete for no-op startup writes."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import re
import sqlite3
import threading

import pytest

from universal_userio import store as store_module
from universal_userio.store import SQLiteUserIOStore


@contextmanager
def held_writer(path):
    writer = sqlite3.connect(path)
    writer.execute("BEGIN IMMEDIATE")
    try:
        yield writer
    finally:
        writer.rollback()
        writer.close()


def initialize(path):
    store = SQLiteUserIOStore(path)
    try:
        owner = store.seed_owner("fixture-owner", "fixture-password")
        access = store.issue_access_token(owner.user_id)
        with store._connection:
            store._connection.execute(
                "UPDATE search_index_state SET value='1' WHERE key='text_backfill_complete'")
        return owner.user_id, access
    finally:
        store.close()


def test_initialized_store_opens_without_competing_for_unchanged_bootstrap(tmp_path, monkeypatch):
    path = tmp_path / "ready.sqlite"
    owner_id, access = initialize(path)
    monkeypatch.setattr(store_module, "SQLITE_BUSY_TIMEOUT_MS", 1000)
    statements = []
    with held_writer(path):
        original_connect = sqlite3.connect

        def trace_connect(*args, **kwargs):
            connection = original_connect(*args, **kwargs)
            connection.set_trace_callback(statements.append)
            return connection

        with monkeypatch.context() as context:
            context.setattr(store_module.sqlite3, "connect", trace_connect)
            reopened = SQLiteUserIOStore(path)
            try:
                assert reopened.owner().user_id == owner_id
                assert reopened.authenticate_token(access).user_id == owner_id
                assert reopened._connection.execute(
                    "SELECT value FROM search_index_state WHERE key='text_backfill_complete'").fetchone()[0] == "1"
                # The existing UDF still works on the newly opened connection.
                assert reopened._connection.execute(
                    "SELECT userio_search_text('Ёлка')").fetchone()[0] == "елка"
            finally:
                reopened.close()

    assert not any(sql.lstrip().upper().startswith("BEGIN IMMEDIATE") for sql in statements)
    assert not any("INSERT OR IGNORE INTO settings VALUES ('service_owner_user_id'" in sql
                   or "INSERT OR IGNORE INTO search_index_state" in sql for sql in statements)


@pytest.mark.parametrize("missing", ["owner_setting", "attachment_trigger", "search_marker"])
def test_missing_bootstrap_piece_still_requires_writer_then_repairs(tmp_path, monkeypatch, missing):
    path = tmp_path / f"{missing}.sqlite"
    owner_id, access = initialize(path)
    with sqlite3.connect(path) as db:
        if missing == "owner_setting":
            db.execute("DELETE FROM settings WHERE key='service_owner_user_id'")
        elif missing == "attachment_trigger":
            db.execute("DROP TRIGGER attachment_text_change")
        else:
            db.execute("DELETE FROM search_index_state WHERE key='text_backfill_complete'")

    monkeypatch.setattr(store_module, "SQLITE_BUSY_TIMEOUT_MS", 1000)
    with held_writer(path):
        with pytest.raises(sqlite3.OperationalError, match="locked"):
            SQLiteUserIOStore(path)

    repaired = SQLiteUserIOStore(path)
    try:
        assert repaired.owner().user_id == owner_id
        assert repaired.authenticate_token(access).user_id == owner_id
        assert repaired._connection.execute(
            "SELECT 1 FROM sqlite_master WHERE type='trigger' AND name='attachment_text_change'").fetchone()
        expected = "0" if missing == "search_marker" else "1"
        assert repaired._connection.execute(
            "SELECT value FROM search_index_state WHERE key='text_backfill_complete'").fetchone()[0] == expected
    finally:
        repaired.close()


@pytest.mark.parametrize("malformed", ["mismatch", "blob"])
def test_malformed_owner_setting_does_not_take_fast_path_or_reassign(tmp_path, monkeypatch, malformed):
    path = tmp_path / f"{malformed}.sqlite"
    initialize(path)
    store = SQLiteUserIOStore(path)
    try:
        value = (store.register_user("fixture-other", "fixture-password").user_id
                 if malformed == "mismatch" else sqlite3.Binary(b"fixture-invalid"))
        with store._connection:
            store._connection.execute(
                "UPDATE settings SET value=? WHERE key='service_owner_user_id'", (value,))
        original = tuple(store._connection.execute(
            "SELECT value, typeof(value) FROM settings WHERE key='service_owner_user_id'").fetchone())
    finally:
        store.close()

    monkeypatch.setattr(store_module, "SQLITE_BUSY_TIMEOUT_MS", 1000)
    with held_writer(path):
        with pytest.raises(sqlite3.OperationalError, match="locked"):
            SQLiteUserIOStore(path)
    reopened = SQLiteUserIOStore(path)
    try:
        assert tuple(reopened._connection.execute(
            "SELECT value, typeof(value) FROM settings WHERE key='service_owner_user_id'").fetchone()) == original
    finally:
        reopened.close()


def test_competing_first_owner_bootstraps_keep_one_exact_owner(tmp_path):
    path = tmp_path / "bootstrap.sqlite"
    stores = [SQLiteUserIOStore(path), SQLiteUserIOStore(path)]
    with stores[0]._connection:
        stores[0]._connection.execute("DELETE FROM settings WHERE key='service_owner_user_id'")
        stores[0]._connection.execute("DELETE FROM users WHERE role='owner'")
    barrier = threading.Barrier(2, timeout=5)

    def bootstrap(store):
        barrier.wait()
        with store._lock, store._connection:
            store._bootstrap_owner()
        return store.owner().user_id

    try:
        with ThreadPoolExecutor(max_workers=2) as pool:
            futures = [pool.submit(bootstrap, store) for store in stores]
            assert [future.result(timeout=10) for future in futures] == ["user_owner", "user_owner"]
        assert stores[0]._connection.execute("SELECT count(*) FROM users WHERE role='owner'").fetchone()[0] == 1
        assert stores[0]._connection.execute(
            "SELECT value FROM settings WHERE key='service_owner_user_id'").fetchone()[0] == "user_owner"
    finally:
        for store in stores:
            store.close()

def test_search_guard_covers_every_object_created_by_current_initializer(tmp_path, monkeypatch):
    # A new idempotent DDL statement must extend the fast-path guard;
    # otherwise a future schema migration could be accidentally skipped.
    from universal_userio import search

    statements = []
    initialize_search = search.initialize_search

    def capture(store):
        store._connection.set_trace_callback(statements.append)
        try:
            initialize_search(store)
        finally:
            store._connection.set_trace_callback(None)

    monkeypatch.setattr(search, "initialize_search", capture)
    store = SQLiteUserIOStore(tmp_path/"fresh.sqlite")
    try:
        explicit_ddl = re.compile(
            r"^\s*CREATE\s+(?:UNIQUE\s+|VIRTUAL\s+)?(TABLE|INDEX|TRIGGER)\s+"
            r"(?:IF NOT EXISTS\s+)?([a-z_][a-z0-9_]*)", re.IGNORECASE)
        created = {(match.group(1).lower(), match.group(2))
                   for sql in statements if (match := explicit_ddl.match(sql))}
        assert created == search._SEARCH_INIT_OBJECTS
        assert search._search_schema_ready(store._connection)
    finally:
        store.close()


def test_ready_search_does_not_commit_or_rollback_callers_existing_transaction(tmp_path):
    from universal_userio.search import initialize_search

    store = SQLiteUserIOStore(tmp_path/"caller.sqlite")
    try:
        db = store._connection
        db.execute("BEGIN IMMEDIATE")
        db.execute("INSERT INTO settings VALUES ('fixture-transaction','uncommitted')")
        initialize_search(store)
        assert db.in_transaction
        assert db.execute("SELECT value FROM settings WHERE key='fixture-transaction'").fetchone()[0] == "uncommitted"
        db.rollback()
        assert db.execute("SELECT 1 FROM settings WHERE key='fixture-transaction'").fetchone() is None
    finally:
        store.close()


def test_malformed_backfill_marker_does_not_take_fast_path_or_change_value(tmp_path, monkeypatch):
    path = tmp_path/"invalid-marker.sqlite"
    initialize(path)
    with sqlite3.connect(path) as db:
        db.execute("UPDATE search_index_state SET value='fixture-invalid' WHERE key='text_backfill_complete'")
    monkeypatch.setattr(store_module, "SQLITE_BUSY_TIMEOUT_MS", 1000)
    with held_writer(path):
        with pytest.raises(sqlite3.OperationalError, match="locked"):
            SQLiteUserIOStore(path)
    reopened = SQLiteUserIOStore(path)
    try:
        assert reopened._connection.execute(
            "SELECT value FROM search_index_state WHERE key='text_backfill_complete'").fetchone()[0] == "fixture-invalid"
    finally:
        reopened.close()
