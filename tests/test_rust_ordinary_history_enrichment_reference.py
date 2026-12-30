"""Actual legacy stored conversation header/message enrichment only.

The Python reference uses a disposable fictional store and the actual
conversation() function (including its existing no-op expiry of this fixture).
Drafts and HTTP-only provider/audio enrichment are deliberately excluded.
No real store, provider, attachment download, network or read ACK.
"""
import json
import os
from pathlib import Path
from unittest.mock import patch

from universal_userio.store import SQLiteUserIOStore

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "rust/userio-read-store/tests/fixtures"
CASES = FIXTURES / "ordinary_history_enrichment.json"


def reference():
    with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION": "python"}, clear=True):
        store = SQLiteUserIOStore(":memory:")
        try:
            with store._connection:
                store._connection.executescript((FIXTURES / "ordinary_history_enrichment.sql").read_text())
            cases = []
            for owner, cid in [
                ("owner-a", "history-alias"),
                ("owner-a", "max-group"),
                ("owner-a", "sms-detail"),
                ("owner-a", "empty"),
                ("owner-a", "phone"),
                ("owner-a", "foreign"),
                ("owner-a", "chain"),
                ("owner-a", "tg/detail"),
                ("owner-b", "tg%2Fdetail"),
            ]:
                result = store.conversation(cid, user_id=owner)
                case = {"owner": owner, "id": cid}
                if result is None:
                    case["outcome"] = "missing"
                elif result["source"] == "phone":
                    case["outcome"] = "phone"
                else:
                    # Do not publish a fake full GET or draft projection.
                    messages = result.pop("messages")
                    result.pop("drafts")
                    case.update(outcome="stored", header=result, messages=messages)
                cases.append(case)
            return cases
        finally:
            store.close()


def test_exact_ordinary_stored_enrichment_reference():
    cases = reference()
    assert cases == json.loads(CASES.read_text())
    first, group, sms = cases[:3]
    assert first["header"]["display_name"] == "First Last"
    assert first["header"]["history"] == {"status": "complete", "oldest_id": 9, "fetched_count": 123}
    assert [row["message_id"] for row in first["messages"]] == ["a", "b"]
    attachments = first["messages"][0]["attachments"]
    assert [a["idx"] for a in attachments] == [0, 2]
    assert "provider_media_id" not in attachments[0] and attachments[1]["provider_media_id"] == "fixture-media"
    assert "outbox_receipt" not in first["messages"][1]
    assert [row["sender_name"] for row in group["messages"]] == ["Fictional Member", ""]
    assert [row.get("outbox_receipt") for row in sms["messages"]].count("fictional-receipt") == 1
    assert all(row.get("outbox_receipt") is None for row in sms["messages"] if row["message_id"] != "s1")
    assert "drafts" not in first["header"] and "can_edit" not in first["messages"][1]


if __name__ == "__main__":
    CASES.write_text(json.dumps(reference(), ensure_ascii=False, indent=2) + "\n")
