"""Execute existing bridge redemption with fictional inputs and a no-write spy.

This tests the legacy algorithm and call ordering, not a transaction or actual
native verifier. No ticket/session is issued or persisted, and no DB is opened.
"""
import base64
import hashlib
from contextlib import nullcontext
from types import SimpleNamespace
from unittest.mock import patch

from universal_userio.store import SQLiteUserIOStore

AUDIENCE = "https://userio.dmo.airlockrun.ru"
TICKET = "t" * 40
VERIFIER = "v" * 43
CHALLENGE = base64.urlsafe_b64encode(hashlib.sha256(VERIFIER.encode("ascii")).digest()).decode().rstrip("=")


class NoWriteConnection:
    def __init__(self, row=None, delete_count=0):
        self.row = row
        self.delete_count = delete_count
        self.calls = []
        self.inside = False

    def __enter__(self):
        assert not self.inside
        self.inside = True
        return self

    def __exit__(self, *_exc):
        self.inside = False

    def execute(self, query, args):
        assert self.inside
        # Record only synthetic call receipts; never execute SQL or modify data.
        query = " ".join(query.split())
        self.calls.append((query, args))
        if query.startswith("SELECT "):
            assert "WHERE ticket_hash=? AND audience=? AND expires_at>?" in query
            return SimpleNamespace(fetchone=lambda: self.row)
        if query.startswith("DELETE "):
            assert query == "DELETE FROM web_session_tickets WHERE ticket_hash=?"
            return SimpleNamespace(rowcount=self.delete_count)
        raise AssertionError("unexpected operation")


def _redeem(connection, ticket=TICKET, verifier=VERIFIER, audience=AUDIENCE):
    pseudo_store = SimpleNamespace(_lock=nullcontext(), _connection=connection,
                                   _token_hash=SQLiteUserIOStore._token_hash)
    with patch("universal_userio.store.time.time", return_value=100.0):
        return SQLiteUserIOStore.redeem_web_session_ticket(
            pseudo_store, ticket=ticket, code_verifier=verifier, audience=audience,
        )


def test_legacy_redeem_checks_shape_and_proof_before_consumption():
    row = {"user_id": "fictional-user", "code_challenge": CHALLENGE, "source_token_id": None}
    for ticket, verifier in [(TICKET[:-1], VERIFIER), (TICKET, VERIFIER[:-1]),
                             (TICKET + "!", VERIFIER), (TICKET, VERIFIER + "é")]:
        db = NoWriteConnection(row, 1)
        assert _redeem(db, ticket=ticket, verifier=verifier) is None
        assert db.calls == []
    db = NoWriteConnection(row, 1)
    assert _redeem(db, verifier="w" * 43) is None
    assert len(db.calls) == 1
    assert db.calls[0][1] == (hashlib.sha256(TICKET.encode()).digest(), AUDIENCE, 100.0)
    # A missing/expired/mismatched-audience result from SQL cannot be consumed.
    db = NoWriteConnection(None, 1)
    assert _redeem(db) is None
    assert len(db.calls) == 1


def test_legacy_success_requires_exactly_one_consumption():
    row = {"user_id": "fictional-user", "code_challenge": CHALLENGE, "source_token_id": None}
    for count in (0, 1, 2):
        db = NoWriteConnection(row, count)
        assert _redeem(db) == (("fictional-user", None) if count == 1 else None)
        assert len(db.calls) == 2
        digest = hashlib.sha256(TICKET.encode()).digest()
        assert db.calls[0][1] == (digest, AUDIENCE, 100.0)
        assert db.calls[1][1] == (digest,)


def test_legacy_digest_fictional_standard_encoding():
    # Fixed independent Python hashlib/base64 fixture mirrored by Rust tests.
    assert hashlib.sha256(VERIFIER.encode()).hexdigest() == "ef0fd8345f4349f21d3dffe94634aaeb8ebf90fafedbea3d340975e891a085d3"
    assert CHALLENGE == "7w_YNF9DSfIdPf_pRjSq646_kPr-2-o9NAl16JGghdM"

def test_legacy_proof_exact_unpadded_challenge():
    # The real legacy method compares the deterministic proof, before any
    # consumption. The connection is only a no-write spy.
    for stored in ("x" + CHALLENGE[1:], CHALLENGE[:-1] + "x",
                   CHALLENGE + "=", CHALLENGE[:-1]):
        db = NoWriteConnection({"user_id": "fictional-user", "code_challenge": stored}, 1)
        assert _redeem(db) is None
        assert len(db.calls) == 1
