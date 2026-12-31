"""Actual legacy owned grant audit on synthetic readonly SQLite only."""
import os
from pathlib import Path
from unittest.mock import patch

from universal_userio.contracts import UserPrincipal
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.profile_sharing import ProfileSharing
from universal_userio.store import SQLiteUserIOStore

FIXTURE = Path(__file__).resolve().parents[1] / "rust/userio-read-store/tests/fixtures/profile_share_audit.sql"


def test_owned_profile_audit_is_bounded_and_scope_preserving():
    with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION": "python"}, clear=True):
        store = SQLiteUserIOStore(":memory:")
        try:
            ProfileSharing(store, object())
            store._connection.executescript(FIXTURE.read_text())
            store._connection.execute("PRAGMA query_only=ON")
            before = store._connection.total_changes

            def call(share_id, **flags):
                principal = UserPrincipal("fictional-other-owner", "fixture", "member", **flags)
                surface = UserIOMcpSurface(store, object(), principal=principal)
                return surface.dispatch("userio.profile_share.audit", {"share_id": share_id})

            expected = [{"actor_id": "third", "operation": "fixture-op", "outcome": "ok",
                         "action_id": None if i == 205 else f"action-{i}", "at": float(i)}
                        for i in range(205, 5, -1)]
            assert call("outgoing-revoked") == {"ok": True, "events": expected}
            assert call("own-empty") == {"ok": True, "events": []}
            for denied in ["incoming", "foreign", "case-mismatch", "missing"]:
                assert call(denied) == {"ok": False, "error": "share_not_found"}
            for flags in [{"service_account": True}, {"read_only": True}, {"messenger_grants": ()}]:
                assert call("outgoing-revoked", **flags)["ok"] is False
            assert store._connection.total_changes == before
        finally:
            store.close()
