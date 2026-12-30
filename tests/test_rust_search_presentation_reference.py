"""Actual existing search result display-only reference on synthetic rows."""
import json
from pathlib import Path

from universal_userio.search import _hit

FIXTURE = Path(__file__).resolve().parents[1] / "rust/userio-core/tests/fixtures/search_presentation.json"


class SyntheticStore:
    _core_read_evaluator = None

    def attachments_for_message(self, *, source, message_id, user_id):
        assert user_id == "fixture-owner"
        return []


def test_native_search_presentation_reference():
    for case in json.loads(FIXTURE.read_text()):
        value = case["input"]
        row = dict(value, account_ref="fixture-account", peer_id="fixture-peer",
                   direction="incoming", sender="fixture-sender", sender_name="fixture",
                   conversation_kind="direct", provider_thread_id="", provider_reply_to="",
                   display_name="fixture", received_at=1.0, peer_username="")
        # Actual Python _hit; fake read-only attachment evidence, no provider,
        # no DB, no effects. Bodies are plain already-rendered text (including
        # the Gmail case), so HTML rendering is intentionally outside parity.
        result = _hit(SyntheticStore(), "fixture-owner", row, kind="exact",
                      score=1.0, base_url=value["base_url"])
        observed = {key: result[key] for key in ("channel", "snippet", "deep_link")}
        assert observed == case["expected"], case["name"]
