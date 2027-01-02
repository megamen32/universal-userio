"""Actual Python connector page/item checks up to passive import planning.

All provider, scoped lookup, projection and import boundaries are synthetic.
No database, network, provider read acknowledgement, or real data.
"""
import json
from pathlib import Path
from types import SimpleNamespace

import pytest

from universal_userio import connector_live_history

FIXTURE = Path(__file__).resolve().parents[1] / "rust/userio-core/tests/fixtures/live_history_plan.json"


@pytest.mark.parametrize("case", json.loads(FIXTURE.read_text()), ids=lambda case: case["name"])
def test_live_history_plan_reference(case, monkeypatch):
    value = case["input"]
    scope = value["scope"]
    evidence = {row["message_id"]: row for row in value["evidence"]}
    reads, projected, imports = [], [], []

    class Store:
        def message(self, mid, *, source, user_id):
            assert source == scope["channel"] and user_id == scope["owner_id"]
            assert all(evidence[mid][key] == scope[key] for key in scope)
            reads.append(mid)
            existing = evidence[mid]["existing_conversation_id"]
            return None if existing is None else {"conversation_id": existing}

        def ingest_history_page(self, prepared, *, conversation, user_id, account_ref,
                                poll_observations=None, poll_evaluator=None):
            # Capture only the boundary call, never write.
            assert user_id == scope["owner_id"] and account_ref == scope["account_ref"]
            assert conversation["id"] == scope["conversation_id"]
            imports.append(prepared)
            return {}

    def project(conversation, item):
        assert (conversation["id"], conversation["account_ref"], conversation["peer_id"], conversation["source"]) == (scope["conversation_id"], scope["account_ref"], scope["peer_id"], scope["channel"])
        mid = item["message_id"]
        projected.append(mid)
        return {"source": {"provider_message_id": evidence[mid]["normalized_provider_message_id"]}}

    page = {"messages": value["items"], "next_cursor": "", "partial": False,
            "more_stored": False, "page_limit": max(1, len(value["items"]))}
    if value["mode"] == "relay":
        page["omitted_count"] = 0
    elif value["mode"] == "mirror":
        page.update(exhausted=False, projection_complete=True,
                    coverage="bounded_native_history_page", observed_at=1,
                    native_boundary={"before_id": 1, "oldest_id": None, "fetched": None,
                                     "terminal_empty": False},
                    native_fetched=None, provider_read_acknowledged=False)

    class Registry:
        def execute(self, user, account, operation, payload, **kwargs):
            assert user == scope["owner_id"] and account == scope["account_ref"]
            assert operation == "history.refresh" and payload["conversation_id"] == scope["conversation_id"]
            return page

    # Stop before real envelope conversion or attachment reconciliation; these
    # are deliberately outside the identity plan under test.
    monkeypatch.setattr(connector_live_history, "_passive_history_media",
                        lambda api, conv, item, existing: item["media"])
    monkeypatch.setattr(connector_live_history, "inbox_message_from_envelope",
                        lambda envelope, *, received_at: envelope)
    connector = SimpleNamespace(relay_evidence=value["mode"] == "relay",
                                mirror_evidence=value["mode"] == "mirror",
                                prepare_projection=lambda item, conv: item)
    api = SimpleNamespace(user=scope["owner_id"], store=Store(), _project=project)
    conv = {"id": scope["conversation_id"], "peer_id": scope["peer_id"],
            "source": scope["channel"], "account_ref": scope["account_ref"],
            "conversation_kind": "direct"}
    def invoke():
        return connector_live_history.refresh_history(api, Registry(), scope["account_ref"],
                                                       conv, page["page_limit"], "", connector=connector)
    if not case["valid"]:
        with pytest.raises(ValueError, match="invalid_provider_history"):
            invoke()
        assert imports == []  # even if a previous item was already prepared
    else:
        response = invoke()
        mids = [item["source"]["message_id"] for item in value["items"]]
        assert reads == projected == mids
        assert response["provider_read_acknowledged"] is False
        if value["mode"] == "mirror":
            assert imports == []
        else:
            assert len(imports) == 1
            if value["mode"] == "relay":
                assert [item["source"]["message_id"] for item in imports[0]] == mids
            else:
                assert [item["message_id"] for item in imports[0]] == mids
