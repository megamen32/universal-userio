"""Synthetic already-fetched MAX catalog projection, no connector effects beyond fake reads."""
import json

import pytest
from universal_userio import max_ingress
from universal_userio.rust_core_binding import CoreBindingError


class FakeClient:
    profile = {'profile': {'contact': {'id': 7}}}

    def __init__(self):
        self.calls = []
        self.rows = [
            {'id': 0, 'participants': {'7': {}, '42': {}}},
            {'id': 10, 'participants': {'7': {}, '42': {}, '99': {}}},
            {'id': 11, 'participants': {'99': {}}, 'title': 'Explicit'},
            {'id': 12, 'participants': {'77': {}, '42': {}}},
            {'id': 13, 'participants': {'99': {}}},
            {'id': 10, 'participants': {'42': {}}, 'title': 'Replacement'},
            {'participants': {}},
        ]

    def chats(self, *, count):
        self.calls.append(('chats', count))
        return self.rows

    def contacts(self, ids):
        self.calls.append(('contacts', ids))
        return [
            {'id': 42, 'names': [{'name': ''}, {'name': 'Alice'}]},
            {'id': 99, 'names': [{'name': 'Old'}]},
            {'id': 99, 'names': [{'name': 'Latest'}, {'name': 'Ignored'}]},
        ]


EXPECTED = {'0': 'Избранное', '10': 'Replacement', '11': 'Explicit',
            '12': '12', '13': 'Latest', 'None': 'None'}


def test_catalog_actual_legacy_and_selected_native_paths(monkeypatch):
    monkeypatch.setenv('USERIO_CORE_READ_VALIDATION', 'python')
    client = FakeClient()
    rows, titles = max_ingress.chat_catalog(client)
    assert rows is client.rows and titles == EXPECTED
    assert client.calls == [('chats', 50), ('contacts', [42, 77, 99])]

    seen = []
    def evaluate(raw):
        request = json.loads(raw)
        seen.append(request)
        assert request['operation'] == 'max.project_catalog_titles'
        data = request['input']
        assert data['own'] == '7'
        assert data['chats'][1] == {'id': '10', 'title': '', 'participants': ['7', '42', '99']}
        assert data['users'][0] == {'id': '42', 'name': 'Alice'}
        return json.dumps({'version': 1, 'request_id': request['request_id'], 'ok': True,
                           'result': {'titles': dict(reversed(list(EXPECTED.items())))}}).encode()
    monkeypatch.setenv('USERIO_CORE_READ_VALIDATION', 'rust')
    monkeypatch.setattr(max_ingress, 'configured_read_evaluator', lambda: evaluate)
    new = FakeClient()
    rows, titles = max_ingress.chat_catalog(new)
    assert rows is new.rows and titles == EXPECTED and len(seen) == 1
    assert list(titles) == list(EXPECTED)
    assert new.calls == client.calls


def test_catalog_fails_on_incomplete_native_result(monkeypatch):
    def evaluate(raw):
        request = json.loads(raw)
        return json.dumps({'version': 1, 'request_id': request['request_id'], 'ok': True,
                           'result': {'titles': {'0': 'Избранное'}}}).encode()
    monkeypatch.setattr(max_ingress, 'configured_read_evaluator', lambda: evaluate)
    with pytest.raises(CoreBindingError):
        max_ingress.chat_catalog(FakeClient())
