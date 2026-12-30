"""Optional formatting of a prepared draft: neutral spans over its exact text."""
import copy

import pytest

from universal_userio import draft_formatting
from universal_userio.connector_contract import ConnectorRegistry
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

ACCOUNT, GROUP = 'telegram:1', '-1001204902018'
TEXT = '👋 Привет, сайт'
SPANS = [{'type': 'bold', 'offset': 3, 'length': 6},
         {'type': 'link', 'url': 'https://example.org', 'offset': 11, 'length': 4}]


def test_offsets_count_utf16_units_after_an_emoji():
    assert draft_formatting.normalize(TEXT, SPANS) == SPANS
    # Offset 1 lies inside the emoji's surrogate pair.
    assert draft_formatting.normalize(TEXT, [{'type': 'bold', 'offset': 1, 'length': 2}]) == []


@pytest.mark.parametrize('broken', [
    [{'type': 'spoiler', 'offset': 0, 'length': 1}],
    [{'type': 'bold', 'offset': 0, 'length': 99}],
    [{'type': 'bold', 'offset': -1, 'length': 1}],
    [{'type': 'link', 'url': 'javascript:alert(1)', 'offset': 0, 'length': 1}],
    [{'type': 'bold', 'offset': 0, 'length': 1, 'extra': True}],
    'bold',
])
def test_broken_spans_leave_plain_text(broken):
    assert draft_formatting.normalize(TEXT, broken) == []


def test_spans_follow_the_stripped_body():
    assert draft_formatting.for_body('  ' + TEXT, TEXT, [
        {'type': 'bold', 'offset': 5, 'length': 6}]) == [{'type': 'bold', 'offset': 3, 'length': 6}]


class Connector:
    def __init__(self, caps):
        self.caps, self.sent = caps, []

    def capabilities(self):
        return self.caps

    def execute(self, request):
        data = request['input']
        if request['operation'] == 'history_page':
            result = {'next_cursor': None, 'messages': [
                {'message_ref': '10320', 'peer_ref': data['peer_ref'], 'text': 'Есть вопрос', 'outgoing': False,
                 'sender': 604, 'date': '2026-12-25T16:14:36Z', 'service': None, 'reply_to': None}]}
        else:
            self.sent.append(data)
            result = {'status': 'sent', 'peer_ref': data['peer_ref'], 'message_ref': '10540'}
        return {'version': 1, 'request_id': request['request_id'], 'ok': True, 'effect': 'accepted',
                'result': result}


def world(tmp_path, caps, linked=False):
    store = SQLiteUserIOStore(tmp_path / 'state.sqlite3')
    user = store.default_user_id
    store.register_account(account_id=ACCOUNT, provider='telegram', display_name='Telegram', enabled=True,
                           can_read=True, can_reply=True, credential_ref='host', user_id=user)
    service, connector = UserIOService(store, None, None), Connector(caps)
    service.connector_registry = ConnectorRegistry({} if linked else {(user, ACCOUNT): [connector]})
    if linked:
        # As account_links.link_connector: a new object on every lookup.
        service.connector_registry.linked = lambda *_: copy.copy(connector)
    surface = UserIOMcpSurface(store, service)
    found = surface.dispatch('userio.messenger.resolve', {
        'account_ref': ACCOUNT, 'peer_id': GROUP, 'provider_message_id': '10320'})
    return surface, connector, found['conversation_id']


def send(surface, chat, **extra):
    draft = surface.dispatch('userio.messages.prepare', {
        'conversation_id': chat, 'text': TEXT, 'request_id': 'f' * 32, **extra})
    assert draft['ok'], draft
    sent = surface.dispatch('userio.messages.send', {
        'draft_id': draft['draft_id'], 'confirm': True, 'expected_text': TEXT,
        'expected_chat_id': chat, 'expected_attachments': []})
    assert sent['ok'] and sent['delivery_status'] == 'delivered', sent
    return draft


def test_a_prepared_draft_carries_its_spans_to_the_connector(tmp_path):
    surface, connector, chat = world(tmp_path, ['history_page', 'reply', 'reconcile', 'formatting'])
    draft = send(surface, chat, entities=SPANS)
    assert draft['body'] == TEXT and draft['entities'] == SPANS
    assert connector.sent[0]['text'] == TEXT and connector.sent[0]['entities'] == SPANS


def test_without_spans_the_connector_gets_the_old_request(tmp_path):
    surface, connector, chat = world(tmp_path, ['history_page', 'reply', 'reconcile'])
    draft = send(surface, chat)
    assert draft['entities'] == []
    assert 'entities' not in connector.sent[0]


def test_broken_spans_never_fail_the_send(tmp_path):
    surface, connector, chat = world(tmp_path, ['history_page', 'reply', 'reconcile', 'formatting'])
    draft = send(surface, chat, entities=[{'type': 'bold', 'offset': 1, 'length': 2}])
    assert draft['entities'] == []
    assert connector.sent[0]['text'] == TEXT and 'entities' not in connector.sent[0]


def test_flags_tell_whether_the_account_shows_formatting(tmp_path):
    for caps, expected in ((['reply', 'reconcile', 'formatting'], True), (['reply', 'reconcile'], False)):
        (tmp_path / str(expected)).mkdir()
        surface, _, _ = world(tmp_path / str(expected), ['history_page', *caps])
        flags = surface.dispatch('userio.messenger.account_read', {'account_ref': ACCOUNT, 'operation': 'flags'})
        assert flags['flags']['formatting'] is expected


def test_a_forward_note_carries_valid_spans_only(tmp_path):
    surface, connector, chat = world(tmp_path, ['history_page', 'reply', 'reconcile', 'forward', 'formatting'])
    for spans, expected in ((SPANS, SPANS), ([{'type': 'bold', 'offset': 1, 'length': 2}], None)):
        connector.sent.clear()
        result = surface.dispatch('userio.messenger.account_write', {
            'account_ref': ACCOUNT, 'operation': 'forward', 'confirm': True, 'peer_ref': GROUP,
            'request_id': 'r' * 32, 'text': TEXT, 'entities': spans,
            'original': {'peer_ref': GROUP, 'message_ref': '10320'}})
        assert result['ok'], result
        assert connector.sent[0].get('entities') == expected


def test_a_file_goes_inline_only_to_a_connector_that_asks_for_it(tmp_path):
    import base64
    import hashlib
    data = b'GIF89a' + b'synthetic'
    media = [{'filename': 'a.gif', 'mime_type': 'image/gif', 'sha256': hashlib.sha256(data).hexdigest(),
              'data_base64': base64.b64encode(data).decode()}]
    for name, extra in (('inline', ['media_inline']), ('linked', ['media_inline']), ('stored', [])):
        (tmp_path / name).mkdir()
        surface, connector, chat = world(tmp_path / name, [
            'history_page', 'reply', 'reconcile', 'formatting', 'media_send', *extra], linked=name == 'linked')
        draft = surface.dispatch('userio.messages.prepare', {
            'conversation_id': chat, 'text': TEXT, 'request_id': 'f' * 32, 'media': media, 'entities': SPANS})
        assert draft['ok'], draft
        sent = surface.dispatch('userio.messages.send', {
            'draft_id': draft['draft_id'], 'confirm': True, 'expected_text': TEXT,
            'expected_chat_id': chat, 'expected_attachments': draft['expected_attachments']})
        assert sent['ok'] and sent['delivery_status'] == 'delivered', sent
        [request] = connector.sent
        [attachment] = request['attachments']
        if extra:
            assert base64.b64decode(attachment['data_base64']) == data and request['entities'] == SPANS
        else:
            assert isinstance(attachment, str) and 'entities' not in request


def test_files_too_big_together_are_refused_and_the_draft_stays_free(tmp_path, monkeypatch):
    import base64
    import hashlib

    from universal_userio import connector_draft
    monkeypatch.setattr(connector_draft, 'INLINE_BYTES', 20)
    media = [{'filename': 'a.gif', 'mime_type': 'image/gif', 'sha256': hashlib.sha256(data).hexdigest(),
              'data_base64': base64.b64encode(data).decode()} for data in (b'GIF89a' + b'1' * 9, b'GIF89a' + b'2' * 9)]
    surface, connector, chat = world(tmp_path, ['history_page', 'reply', 'reconcile', 'media_send', 'media_inline'])
    draft = surface.dispatch('userio.messages.prepare', {
        'conversation_id': chat, 'text': TEXT, 'request_id': 'f' * 32, 'media': media})
    order = {'draft_id': draft['draft_id'], 'confirm': True, 'expected_text': TEXT,
             'expected_chat_id': chat, 'expected_attachments': draft['expected_attachments']}
    assert not surface.dispatch('userio.messages.send', order).get('ok')
    assert connector.sent == []
    monkeypatch.setattr(connector_draft, 'INLINE_BYTES', 100)
    assert surface.dispatch('userio.messages.send', order)['delivery_status'] == 'delivered'
