"""Answering in a group that has never written to the account."""
import pytest

from universal_userio.connector_contract import ConnectorRegistry
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

ACCOUNT, GROUP = 'telegram:1', '-1001204902018'


class Connector:
    """What the session host connector answers for one group."""
    def __init__(self):
        self.rows = {'10320': 'Кто работал с юристами на Авито? \n', '10318': 'Старое'}
        self.sent = []

    def capabilities(self):
        return ['history_page', 'reply', 'reconcile', 'profile']

    def execute(self, request):
        data = request['input']
        if request['operation'] == 'history_page':
            older = [mid for mid in self.rows if int(mid) < int(data['cursor'])]
            result = {'next_cursor': None, 'messages': [
                {'message_ref': mid, 'peer_ref': data['peer_ref'], 'text': self.rows[mid], 'outgoing': False,
                 'sender': 604, 'date': '2026-12-25T16:14:36Z', 'service': None, 'reply_to': None}
                for mid in older[:data['limit']]]}
        elif request['operation'] == 'profile':
            peer = int(data['peer_ref'])
            result = {'profile': {'id': peer, 'kind': 'user' if peer > 0 else 'channel', 'username': None}}
        else:
            self.sent.append(data)
            result = {'status': 'sent', 'peer_ref': data['peer_ref'], 'message_ref': '10540'}
        return {'version': 1, 'request_id': request['request_id'], 'ok': True, 'effect': 'accepted',
                'result': result}


@pytest.fixture
def world(tmp_path):
    store = SQLiteUserIOStore(tmp_path / 'state.sqlite3')
    user = store.default_user_id
    store.register_account(account_id=ACCOUNT, provider='telegram', display_name='Telegram', enabled=True,
                           can_read=True, can_reply=True, credential_ref='host', user_id=user)
    service, connector = UserIOService(store, None, None), Connector()
    service.connector_registry = ConnectorRegistry({(user, ACCOUNT): [connector]})
    return UserIOMcpSurface(store, service), connector


def resolve(surface, message):
    return surface.dispatch('userio.messenger.resolve', {
        'account_ref': ACCOUNT, 'peer_id': GROUP, 'provider_message_id': message})


def test_an_answer_in_a_new_group_goes_out_threaded(world):
    surface, connector = world
    found = resolve(surface, '10320')
    assert found['ok'] and found['message']['text'] == connector.rows['10320']
    assert resolve(surface, '10320')['conversation_id'] == found['conversation_id']
    chat = surface.dispatch('userio.messenger.account_read', {
        'account_ref': ACCOUNT, 'operation': 'conversation', 'peer_ref': GROUP})
    assert chat['result']['conversation_id'] == found['conversation_id']

    draft = surface.dispatch('userio.messages.prepare', {
        'account_ref': ACCOUNT, 'conversation_id': found['conversation_id'], 'text': 'Подскажу по опыту',
        'request_id': 'a' * 32, 'reply_to': {'message_id': '10320', 'thread_id': '',
                                             'expected_text': connector.rows['10320']}})
    assert draft['ok'] and draft['status'] == 'proposed' and connector.sent == []
    sent = surface.dispatch('userio.messages.send', {
        'draft_id': draft['draft_id'], 'confirm': True, 'expected_text': 'Подскажу по опыту',
        'expected_chat_id': found['conversation_id'], 'expected_attachments': []})
    assert sent['ok'] and sent['delivery_confirmed'] and sent['delivery_status'] == 'delivered'
    assert [(item['peer_ref'], item['reply_to']['message_ref']) for item in connector.sent] == [(GROUP, '10320')]


def test_a_deleted_message_is_not_replaced_by_an_older_one(world):
    surface, _ = world
    assert resolve(surface, '10319') == {'ok': False, 'error': 'provider_source_not_found'}


def test_a_person_without_a_username_seen_in_a_group_gets_a_first_message(world):
    surface, connector = world

    def chat(peer):
        return surface.dispatch('userio.messenger.account_read', {
            'account_ref': ACCOUNT, 'operation': 'conversation', 'peer_ref': peer})
    found = chat('604')
    assert found['ok'] and found == chat('604') and connector.sent == []
    draft = surface.dispatch('userio.messages.prepare', {
        'account_ref': ACCOUNT, 'conversation_id': found['result']['conversation_id'], 'text': 'Привет!',
        'request_id': 'b' * 32})
    sent = surface.dispatch('userio.messages.send', {
        'draft_id': draft['draft_id'], 'confirm': True, 'expected_text': 'Привет!',
        'expected_chat_id': draft['conversation_id'], 'expected_attachments': []})
    assert sent['ok'] and sent['delivery_status'] == 'delivered'
    assert [item['peer_ref'] for item in connector.sent] == ['604']
    assert not chat(GROUP)['ok'], 'a group is not opened this way'
