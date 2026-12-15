"""Bind an already claimed draft to a trusted account connector."""
from __future__ import annotations

from .connector_contract import ConnectorError
from .contracts import DeliveryNotSubmittedError


def prepare(service, draft, conversation, user_id):
    store = service._store
    account_ref = str(conversation.get('account_ref') or '')
    registry = service.connector_registry
    if not account_ref or not registry.has_account(user_id, account_ref):
        return None
    account = next((item for item in store.accounts(user_id=user_id)
                    if item['id'] == account_ref), None)
    if not account or not account['enabled'] or 'reply' not in account['capabilities']:
        raise ValueError('account_reply_unavailable')
    peer = str(conversation.get('peer_id') or '')
    if not peer:
        raise ValueError('connector_peer_missing')
    anchor = store.draft_reply_anchor(draft.id, user_id=user_id)
    reply_to = None
    if anchor:
        message = str(anchor.get('provider_message_id') or '')
        text = str(anchor.get('expected_text') or '')
        if not message or not text:
            raise ValueError('connector_reply_anchor_missing')
        reply_to = {'message_ref': message, 'expected_text': text,
                    'thread_ref': str(anchor.get('thread_id') or '') or None}
    attachments = []
    if store._table_exists('max_web_files'):
        from .max_web import MaxWeb
        files = MaxWeb(service, user_id)
        row = files.for_draft(draft.id, conversation)
        if row:
            # The existing draft approval snapshot accepts only an empty attachment list.
            raise ValueError('draft_attachment_approval_unsupported')
    target = {'kind': 'draft', 'conversation_id': draft.conversation_id,
              'peer_ref': peer, 'text': draft.body, 'reply_to': reply_to,
              'attachments': attachments}
    generation = store.draft_delivery_state(draft.id, user_id=user_id)['generation']
    request_id = f'{draft.id}:{generation}'

    def send():
        try:
            result = registry.execute(user_id, account_ref, 'reply', target, request_id=request_id)
        except ConnectorError as error:
            if getattr(error, 'effect', 'unknown') == 'none':
                raise DeliveryNotSubmittedError('connector refused before submission') from None
            raise
        if (not isinstance(result, dict) or result.get('status') != 'sent'
                or result.get('peer_ref') != peer or not isinstance(result.get('message_ref'), str)
                or not result['message_ref'].strip()):
            raise ValueError('connector_receipt_unknown')
        return result['message_ref']

    return send
