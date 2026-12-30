"""Actual legacy secretary store vs exact Rust SQL, fictional rows only."""
from pathlib import Path
from threading import RLock
from types import SimpleNamespace
import sqlite3
import json

import pytest

from universal_userio.store import SQLiteUserIOStore

ROOT = Path(__file__).resolve().parents[1] / "rust/userio-read-store"
REFERENCE = json.loads((ROOT / "tests/fixtures/secretary_store_read_reference.json").read_text())
OWNER = "fictional-owner"


def query(name):
    return (ROOT / "src" / name).read_text()


@pytest.fixture
def store():
    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    db.executescript((ROOT / "tests/fixtures/secretary_store_read.sql").read_text())
    stub = SimpleNamespace(_connection=db, _lock=RLock(), _user=lambda user: user,
                           _secretary_job_record=SQLiteUserIOStore._secretary_job_record)
    yield db, stub
    db.close()


@pytest.mark.parametrize("status,limit", [("accepted", 1), ("accepted", 100), ("completed", 20),
                                           ("running", 20), ("failed", 20)])
def test_exact_list_scope_order_and_optional_projection(store, status, limit):
    db, stub = store
    before = db.total_changes
    expected = SQLiteUserIOStore.conversation_secretary_jobs(stub, status=status, limit=limit, user_id=OWNER)
    rows = db.execute(query("secretary_store_list.sql"), (OWNER, status, limit)).fetchall()
    assert [stub._secretary_job_record(row) for row in rows] == expected == REFERENCE[f"{status}:{limit}"]
    assert all(row["job_id"] != "secretary-" + "d"*32 for row in rows)
    assert db.total_changes == before
    if status == "accepted":
        assert rows[0]["job_id"] == "secretary-" + "b"*32
    if status == "completed":
        assert expected[0]["result"] == "Итог из вымышленных данных"
        assert "error" not in expected[0]


def test_exact_get_same_id_isolated_and_empty_fields_omitted(store):
    db, stub = store
    job_id = "secretary-" + "a"*32
    selected = db.execute(query("secretary_store_get.sql"), (OWNER, job_id)).fetchone()
    expected = SQLiteUserIOStore.conversation_secretary_job(stub, job_id, user_id=OWNER)
    assert stub._secretary_job_record(selected) == expected == REFERENCE["get"]
    assert selected["conversation_id"] == "chat-one"
    assert not ({"session_id", "session_url", "worker_id", "error", "result", "parent_job_id"} & expected.keys())
    foreign = db.execute(query("secretary_store_get.sql"), (OWNER, "secretary-" + "d"*32)).fetchone()
    assert foreign is None
    with pytest.raises(KeyError, match="secretary job not found"):
        SQLiteUserIOStore.conversation_secretary_job(stub, "secretary-" + "d"*32, user_id=OWNER)


@pytest.mark.parametrize("status,limit", [("unknown", 20), ("accepted", 0), ("accepted", 101), ("accepted", True)])
def test_legacy_rejects_bad_query(store, status, limit):
    _, stub = store
    with pytest.raises(ValueError):
        SQLiteUserIOStore.conversation_secretary_jobs(stub, status=status, limit=limit, user_id=OWNER)
