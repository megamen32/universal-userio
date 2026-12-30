"""A send must outlive the peer lookup that a connector may run before it."""
import json

import pytest

from universal_userio import connector_contract
from universal_userio.connector_contract import HttpConnector


class _Response:
    def __enter__(self):
        return self

    def __exit__(self, *args):
        return False

    def read(self, limit):
        return json.dumps({}).encode()


def _timeout_for(monkeypatch, operation):
    seen = []

    class Opener:
        def open(self, request, timeout):
            seen.append(timeout)
            return _Response()

    monkeypatch.setattr(connector_contract.urllib.request, 'build_opener', lambda *handlers: Opener())
    HttpConnector('http://127.0.0.1:1', token='synthetic').execute({'operation': operation})
    return seen[0]


@pytest.mark.parametrize('operation,expected', [('reply', 30), ('history', 5), ('schedule', 120)])
def test_connector_deadline_per_operation(monkeypatch, operation, expected):
    assert _timeout_for(monkeypatch, operation) == expected
