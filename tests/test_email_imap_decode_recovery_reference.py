"""Existing IMAP orchestration and the native fixture share fake effects only."""
import ast
import json
from pathlib import Path
from typing import Any
import pytest


ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/email_imap_decode_recovery_v1.json"


def test_decode_error_releases_session_and_independent_read_succeeds():
    row = json.loads(FIXTURE.read_text())
    source = ast.parse((ROOT / "src/universal_userio/channels/email.py").read_text())
    transport = next(n for n in source.body
                     if isinstance(n, ast.ClassDef) and n.name == "SmtpImapTransport")
    methods = [n for n in transport.body if isinstance(n, ast.FunctionDef)
               and n.name in {"fetch", "fetch_raw"}]
    calls = []

    def fixture_parse(uid, raw):
        if raw == b"synthetic decoder rejection":
            raise ValueError("fixture decode")
        assert raw.endswith(b"fixture body")
        return {"uid": uid, "body": "fixture body"}

    namespace = {"Any": Any, "_quote_mailbox": lambda name: name,
                 "_parse_email_message": fixture_parse}
    exec(compile(ast.Module(body=methods, type_ignores=[]), "imap-fixture", "exec"),
         namespace)

    class Client:
        def select(self, mailbox):
            assert mailbox == "INBOX"
            calls.append("select")

        def uid(self, command, argument, selection):
            if command == "search":
                assert argument is None and selection == "ALL"
                calls.append("search")
                return "OK", [row["uids"].encode()]
            assert command == "fetch" and selection == "(RFC822)"
            key = argument.decode()
            calls.append("fetch:" + key)
            datum = row["rows"][key]
            return datum["status"], [(b"fixture", datum["literal"].encode())]

        def logout(self):
            calls.append("logout")

    def connect(_):
        calls.append("open")
        return Client()

    bound = type("FixtureTransport", (), {"fetch": namespace["fetch"],
                                          "fetch_raw": namespace["fetch_raw"],
                                          "_imap": connect})()
    with pytest.raises(ValueError, match="fixture decode"):
        bound.fetch(limit=2)
    assert calls == row["failed_calls"]
    calls.clear()
    assert bound.fetch_raw(uid=3) == {"uid": 3, "body": "fixture body"}
    assert calls == row["next_calls"]
