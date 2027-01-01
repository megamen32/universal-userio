"""Exact shared synthetic Rust read-store contract, checked against Python Store.

No provider, real user, authorization mock, or production database. The shared
rows and expected values are the same inputs used by the compiled Rust tests.
"""
from pathlib import Path

from universal_userio.store import SQLiteUserIOStore

FIXTURE = Path(__file__).resolve().parents[1] / "rust/userio-read-store/fixtures"


def test_owned_conversation_identity_reference(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "synthetic.sqlite")
    try:
        # Store itself installs the real schema/migrations. Only synthetic
        # records are inserted, without any account/provider credentials.
        with store._lock, store._connection:
            store._connection.executescript((FIXTURE / "conversation_identity.sql").read_text())
        for line in (FIXTURE / "conversation_identity.cases").read_text().splitlines():
            owner, requested, cid, source, account_ref, peer_id = line.split("|")
            expected = (None if cid == "-" else
                        {"id": cid, "source": source, "account_ref": account_ref, "peer_id": peer_id})
            assert store.conversation_identity(requested, user_id=owner) == expected
    finally:
        store._connection.close()
