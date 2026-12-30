"""Header parity fixture against the actual Python connector boundary only."""
import json
from pathlib import Path
from types import SimpleNamespace

import pytest

from universal_userio import connector_live_history

FIXTURE = Path(__file__).resolve().parents[1] / "rust/userio-core/tests/fixtures/live_history_header.json"


class HeaderAccepted(Exception):
    """Stop at the existing identity gate; never reach stores or imports."""


@pytest.mark.parametrize("case", json.loads(FIXTURE.read_text()), ids=lambda case: case["name"])
def test_live_history_header_reference(case, monkeypatch):
    value = case["input"]
    calls = []

    class Registry:
        def execute(self, user, account, operation, payload, **kwargs):
            calls.append((user, account, operation, payload))
            return value["page"]

    def stop_after_header(_ids, *, evaluator):
        raise HeaderAccepted()

    monkeypatch.setattr(connector_live_history, "unique_live_history_ids", stop_after_header)
    connector = SimpleNamespace(relay_evidence=value["mode"] == "relay",
                                mirror_evidence=value["mode"] == "mirror")
    api = SimpleNamespace(user="synthetic-owner", store=SimpleNamespace())
    conv = {"id": "synthetic-room"}
    expected = HeaderAccepted if case["valid"] else ValueError
    with pytest.raises(expected) as result:
        connector_live_history.refresh_history(api, Registry(), "synthetic-account",
                                               conv, value["limit"], "", connector=connector)
    if not case["valid"]:
        assert str(result.value) == "invalid_provider_history"
    assert calls == [("synthetic-owner", "synthetic-account", "history.refresh",
                      {"conversation_id": "synthetic-room", "limit": value["limit"], "cursor": ""})]
