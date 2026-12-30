"""Synthetic VK personal/community runtime presentation, no provider calls."""
import json
import pytest
from universal_userio import account_connections as ac
from universal_userio.rust_core_binding import CoreBindingError


def project(mode, row):
    kwargs = {'account_id': 'vk:fixture', 'peer_id': 123, 'row': row}
    if mode == 'personal':
        return ac.vk_personal_message(**kwargs, reconciled=True)
    return ac.vk_community_message(**kwargs, group_id=456, reconciled=True)


@pytest.mark.parametrize('mode', ['personal', 'community'])
def test_runtime_selected_text_projection_preserves_legacy_message(mode, monkeypatch):
    rows = [
        {'id': 1, 'date': 100, 'from_id': 123, 'text': 'я🙂' * 25001},
        {'id': 2, 'date': 101, 'from_id': 123, 'attachments': [{'type': 'unsupported'}]},
        {'id': 3, 'date': 102, 'from_id': 123, 'text': '   '},
        {'id': 4, 'date': 103, 'from_id': 123},
        {'id': True, 'date': 104, 'from_id': 123, 'text': 'bad identity'},
    ]
    monkeypatch.setenv('USERIO_CORE_READ_VALIDATION', 'python')
    expected = [project(mode, row) for row in rows]
    seen = []
    def evaluate(raw):
        request = json.loads(raw)
        seen.append(request)
        assert request['operation'] == 'vk.project_message_text'
        data = request['input']
        body = (data['text'] or ('[Вложение VK]' if data['has_attachments'] else ''))[:50000]
        return json.dumps({'version': 1, 'request_id': request['request_id'], 'ok': True,
                           'result': {'body': body or None}}).encode()
    monkeypatch.setenv('USERIO_CORE_READ_VALIDATION', 'rust')
    monkeypatch.setattr(ac, 'configured_read_evaluator', lambda: evaluate)
    actual = [project(mode, row) for row in rows]
    assert actual == expected and len(seen) == 4
    assert set(seen[1]['input']) == {'text', 'has_attachments'}
    assert seen[1]['input'] == {'text': '', 'has_attachments': True}
    assert actual[1].body == '[Вложение VK]'
    assert len(actual[0].body) == 50000 and actual[2].body == '   '


def test_native_projection_cannot_drop_nonempty_row(monkeypatch):
    def evaluate(raw):
        request = json.loads(raw)
        return json.dumps({'version':1, 'request_id':request['request_id'], 'ok':True,
                           'result':{'body':None}}).encode()
    monkeypatch.setattr(ac, 'configured_read_evaluator', lambda: evaluate)
    with pytest.raises(CoreBindingError):
        project('community', {'id':1, 'date':12, 'text':'nonempty'})
