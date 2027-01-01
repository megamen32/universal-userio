"""Actual Python HTMLParser events and search._hit display reference, fictional HTML."""
from html.parser import HTMLParser
import json
from pathlib import Path
import re

from universal_userio.channels.gmail import html_to_accessible_text
from universal_userio.search import _hit

FIXTURE = Path(__file__).resolve().parents[1] / "rust/userio-core/tests/fixtures"


class Events(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.events = []

    def handle_starttag(self, tag, attrs):
        self.events.append(dict(kind="start", tag=tag, attrs=[list(x) for x in attrs]))

    def handle_startendtag(self, tag, attrs):
        self.events.append(dict(kind="self_closing", tag=tag, attrs=[list(x) for x in attrs]))

    def handle_endtag(self, tag):
        self.events.append(dict(kind="end", tag=tag))

    def handle_data(self, data):
        self.events.append(dict(kind="data", text=data))


class SyntheticStore:
    _core_read_evaluator = None

    def attachments_for_message(self, *, source, message_id, user_id):
        assert user_id == "fixture-owner"
        return []


def actual(case):
    channel, body = case["channel"], case["body"]
    is_html = channel == "gmail" and bool(re.search(
        r"<(?:!doctype|html|head|body|div|p|table|span)(?:\s|>)", body, re.I))
    parser = Events()
    if is_html:
        try:
            parser.feed(body[:128000])
            parser.close()
        except (AssertionError, ValueError):
            pass
    rendered = (html_to_accessible_text(body[:128000]) or "HTML-письмо — откройте исходник") if is_html else body
    row = dict(source=channel, conversation_id="fixture-room", message_id="fixture-message",
               body=body, account_ref="fixture-account", peer_id="peer", sender="fixture",
               direction="incoming", sender_name="", conversation_kind="direct",
               provider_thread_id="", provider_reply_to="", display_name="fixture",
               received_at=1.0, peer_username="")
    result = _hit(SyntheticStore(), "fixture-owner", row, kind="exact", score=1.0)
    assert result["snippet"] == rendered[:300]
    return dict(is_html=is_html, events=parser.events, rendered=rendered)


def test_native_search_html_text_reference():
    for filename in ("search_html_text.json", "search_html_text_edge_cases.json"):
        for case in json.loads((FIXTURE / filename).read_text()):
            assert actual(case) == {key: case[key] for key in ("is_html", "events", "rendered")}, case["name"]
