"""Public reconciliation uses original provider evidence without resending."""
import pytest

from test_whatsapp_delivery_reconciliation import fixture, REF, PEER, ID
from universal_userio.mcp_surface import UserIOMcpSurface


@pytest.mark.parametrize('state', ['sent', 'unknown'])
def test_public_reconciliation_requires_exact_original_receipt(tmp_path, state):
    service, draft_id = fixture(tmp_path, status={'attempt_id': '', 'account_ref': REF,
        'chat_id': PEER, 'state': state, 'message_id': ID if state == 'sent' else ''})
    service.whatsapp_outbox.status['attempt_id'] = draft_id
    draft = service._store.draft(draft_id)
    surface = UserIOMcpSurface(service._store, service)
    args = {'draft_id': draft_id, 'confirm': True, 'expected_text': draft.body,
            'expected_chat_id': draft.conversation_id, 'expected_attachments': []}
    result = surface.dispatch('userio.draft.reconcile_delivery', args)
    assert result['ok']
    assert result['resolution'] == ('delivered' if state == 'sent' else 'unknown')
    assert result['retry_allowed'] is False
    assert service._store.draft(draft_id).status == ('approved' if state == 'sent' else 'sending')
    assert not [call for call in service.whatsapp_outbox.calls if call[0] == 'send']
    if state == 'unknown':
        assert not surface.dispatch('userio.messages.send', args)['ok']
        assert not [call for call in service.whatsapp_outbox.calls if call[0] == 'send']
