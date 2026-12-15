from universal_userio.contracts import InboxMessage
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore
import pytest


class Registry:
    def __init__(self):
        self.calls = []
        self.registrations = {('owner', 'account'): [object()]}

    def has_account(self, user, account):
        return (user, account) in self.registrations

    def execute(self, user, account, operation, target, *, request_id):
        self.calls.append((user, account, operation, target, request_id))
        return {'status': 'sent', 'peer_ref': target['peer_ref'], 'message_ref': 'synthetic-message'}


def test_approved_draft_dispatches_once_via_registered_connector(tmp_path):
    store = SQLiteUserIOStore(tmp_path / 'store.sqlite3')
    user = store.default_user_id
    store.register_account(account_id='account', provider='synthetic', display_name='Synthetic',
                           can_read=True, can_reply=True, credential_ref='synthetic', user_id=user)
    service = UserIOService(store, None, None)
    registry = Registry()
    registry.registrations = {(user, 'account'): [object()]}
    service.connector_registry = registry
    conversation, _ = service.receive(InboxMessage('synthetic', 'message-1', 'Peer', 'hello', 1,
                                                  peer_id='peer-1'), route_id='synthetic',
                                      account_ref='account', user_id=user)
    surface = UserIOMcpSurface(store, service)
    prepared = surface.dispatch('userio.messages.prepare', {'conversation_id': conversation,
        'text': 'hello back', 'request_id': 'synthetic-draft-0001'})
    assert prepared['ok'], prepared
    args = {'draft_id': prepared['draft_id'], 'confirm': True, 'expected_text': 'wrong',
            'expected_chat_id': conversation, 'expected_attachments': []}
    assert not surface.dispatch('userio.messages.send', args)['ok']
    assert registry.calls == []
    args['expected_text'] = 'hello back'
    result = surface.dispatch('userio.messages.send', args)
    assert result['sent'], result
    assert surface.dispatch('userio.messages.send', args)['sent']
    assert len(registry.calls) == 1
    _, _, operation, target, request_id = registry.calls[0]
    assert operation == 'reply'
    assert target == {'kind': 'draft', 'conversation_id': conversation, 'peer_ref': 'peer-1',
                      'text': 'hello back', 'reply_to': None, 'attachments': []}
    assert request_id


@pytest.mark.parametrize('effect,expected_status', [('none', 'proposed'), ('unknown', 'sending')])
def test_refusal_and_unknown_preserve_claim(tmp_path, effect, expected_status):
    from universal_userio.connector_contract import ConnectorError
    store = SQLiteUserIOStore(tmp_path / 'store.sqlite3')
    user = store.default_user_id
    store.register_account(account_id='account', provider='synthetic', display_name='Synthetic',
                           can_read=True, can_reply=True, credential_ref='synthetic', user_id=user)
    service = UserIOService(store, None, None)
    registry = Registry()
    registry.registrations = {(user, 'account'): [object()]}
    calls = []
    def execute(*args, **kwargs):
        calls.append(kwargs['request_id'])
        error = ConnectorError('synthetic')
        error.effect = effect
        raise error
    registry.execute = execute
    service.connector_registry = registry
    conversation, _ = service.receive(InboxMessage('synthetic', '1', 'Peer', 'hello', 1,
        peer_id='peer-1'), route_id='synthetic', account_ref='account', user_id=user)
    surface = UserIOMcpSurface(store, service)
    draft = surface.dispatch('userio.messages.prepare', {'conversation_id': conversation,
        'text': 'reply', 'request_id': 'synthetic-draft-0002'})['draft_id']
    args = {'draft_id': draft, 'confirm': True, 'expected_text': 'reply',
            'expected_chat_id': conversation, 'expected_attachments': []}
    try:
        surface.dispatch('userio.messages.send', args)
    except ValueError:
        pass
    assert store.draft(draft).status == expected_status
    if effect == 'unknown':
        assert not surface.dispatch('userio.messages.send', args)['ok']
        assert len(calls) == 1
