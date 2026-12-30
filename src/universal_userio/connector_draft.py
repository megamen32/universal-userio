"""Bind an already claimed draft to a trusted account connector."""
from __future__ import annotations

import base64

from .connector_contract import ConnectorError
from .contracts import DeliveryNotSubmittedError

# All files of one `media_inline` request together.
INLINE_BYTES = 16 * 1024 * 1024


def prepare(service, draft, conversation, user_id, expected_snapshot=None):
    store = service._store
    account_ref = str(conversation.get('account_ref') or '')
    registry = service.connector_registry
    account = next((item for item in store.accounts(user_id=user_id)
                    if item['id'] == account_ref), None)
    source = str(conversation.get('source') or '')
    # REMOVE_AFTER 2027-01-10: remove the synthetic SMS registry and unbound account; migrate default
    # device conversations to a persisted owned SMS account with declared reply and status readback.
    if source == 'sms' and not account_ref and not registry.has_account(user_id, 'sms'):
        if any(item['provider'] == 'sms' for item in store.accounts(user_id=user_id)):
            raise ValueError('sms_account_binding_ambiguous')
        from .sms_reply_connector import SMSReplyConnector
        from .connector_contract import ConnectorRegistry
        registry = ConnectorRegistry({(user_id, 'sms'): [SMSReplyConnector(store, service, user_id, 'sms', legacy=True)]})
        account_ref = 'sms'
        account = {'enabled': True, 'capabilities': ['reply']}
    if source == 'chatgpt' or source.startswith('chatgpt:'):
        key = source if source.startswith('chatgpt:') else ''
        accounts = [item for item in store.accounts(user_id=user_id) if item['provider'] == 'chatgpt']
        if account_ref and account_ref != key:
            raise ValueError('chatgpt_account_binding_mismatch')
        if key:
            account_ref = key
            account = next((item for item in accounts if item['id'] == key), None)
        # REMOVE_AFTER 2027-01-10: remove unbound ChatGPT fallback registry; bind each conversation
        # to its persistent owned chat/session connector before approval, with exact original status.
        if not account and not registry.has_account(user_id, account_ref or source):
            if (not key and accounts) or (key and any(item['id'] == key for item in accounts)):
                raise ValueError('chatgpt_account_binding_ambiguous')
            from .chatgpt_reply_connector import ChatGPTReplyConnector
            from .connector_contract import ConnectorRegistry
            binding = account_ref or source
            registry = ConnectorRegistry({(user_id, binding): [ChatGPTReplyConnector(store, service, user_id, binding, legacy=True)]})
            account_ref = binding
            account = {'enabled': True, 'capabilities': ['reply']}
    if source == 'gmail' or source.startswith('gmail:'):
        alias = 'gmail' if source == 'gmail' else source.partition(':')[2]
        matched = next((item for item in store.accounts(user_id=user_id)
                        if item['provider'] == 'gmail' and item['credential_ref'] == 'himalaya:' + alias), None)
        if matched and account_ref in ('', alias, matched['id']):
            account, account_ref = matched, matched['id']
    if not account_ref:
        return None
    # REMOVE_AFTER 2027-01-17: remove per-send default connector registry construction; declare
    # built-in account bindings once during account enrollment/startup and select by operation.
    if not registry.has_account(user_id, account_ref):
        factory = service.connector_draft_defaults.get((account or {}).get('provider'))
        if factory is None:
            return None
        from .connector_contract import ConnectorRegistry
        registry = ConnectorRegistry({(user_id, account_ref): [factory(user_id, account_ref)]})
    if not account or not account['enabled'] or 'reply' not in account['capabilities']:
        if source == 'gmail' or source.startswith('gmail:'):
            from .service import DeliveryUnavailableError
            raise DeliveryUnavailableError('Gmail account is not configured')
        raise ValueError('account_reply_unavailable')
    peer = str(conversation.get('peer_id') or (conversation.get('sender') if source in ('gmail', 'chatgpt', 'sms') or source.startswith(('gmail:', 'chatgpt:')) else '') or '')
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
    state = store.draft_delivery_state(draft.id, user_id=user_id)
    generation, when = state['generation'], state['schedule_date']
    request_id = f'{draft.id}:{generation}'
    snapshot = store.draft_attachment_snapshot(draft.id, user_id=user_id)
    identities = [item[0] for item in snapshot]
    if identities and ((expected_snapshot is None and conversation.get('source') != 'vk')
                       or (expected_snapshot is not None and expected_snapshot.get('expected_attachments') != identities)):
        raise ValueError('draft_snapshot_conflict')

    operation = 'schedule' if when is not None else 'media_send' if store.draft_media_ids(draft.id, user_id=user_id) else 'reply'
    if operation != 'reply':
        if reply_to or len(draft.body) > (1024 if snapshot else 4096):
            raise ValueError('invalid_post_length_or_reply')
    connector, capabilities = registry.select_with_capabilities(user_id, account_ref, operation)
    # A connector without access to the store of uploads takes the bytes in the request itself.
    inline = operation == 'reply' or (operation == 'media_send' and 'media_inline' in capabilities)
    # Refused here nothing is sent; a request too big for the connector would look like an unknown result.
    if inline and operation == 'media_send' and sum(metadata['size'] for _, metadata, _ in snapshot) > INLINE_BYTES:
        raise ValueError('attachments_too_large')

    def send():
        current = store.draft_attachment_snapshot(draft.id, user_id=user_id)
        if [item[0] for item in current] != identities:
            raise DeliveryNotSubmittedError('draft attachment changed before submission')
        attachments = [{**{key: metadata[key] for key in ('filename', 'mime_type', 'size', 'sha256')},
                        'data_base64': base64.b64encode(data).decode('ascii')}
                       for _, metadata, data in current] if inline else [m['upload_id'] for _,m,_ in current]
        target = {'kind': 'draft', 'conversation_id': draft.conversation_id,
                  'peer_ref': peer, 'text': draft.body, 'reply_to': reply_to,
                  'attachments': attachments}
        if when is not None:
            target['schedule_date'] = when
        from . import draft_formatting
        spans = draft_formatting.load(store, draft.id, user_id=user_id) if inline else []
        if spans:
            # Additive: a connector that cannot show styles sends the same plain text.
            target['entities'] = spans
        if conversation.get('source') == 'whatsapp':
            try:
                store.pin_whatsapp_connector_attempt(draft.id, user_id=user_id, account_ref=account_ref,
                                                     peer_id=peer, generation=generation, body=draft.body)
            except Exception:
                raise DeliveryNotSubmittedError('connector claim could not be pinned') from None
        try:
            result = registry.execute(user_id, account_ref, operation, target, request_id=request_id, connector=connector)
        except ConnectorError as error:
            if getattr(error, 'effect', 'unknown') == 'none':
                raise DeliveryNotSubmittedError('connector refused before submission') from None
            raise
        if (not isinstance(result, dict) or result.get('status') != ('scheduled' if when else 'sent')
                or result.get('peer_ref') != peer or not isinstance(result.get('message_ref'), str)
                or not result['message_ref'].strip()):
            # The provider may have accepted the send; the claim stays "sending",
            # so the caller must not be told to try again.
            from .service import DeliveryUnavailableError
            raise DeliveryUnavailableError('Результат отправки неизвестен. Повтор заблокирован.',
                                           code='delivery_outcome_unknown')
        return f"scheduled:{when}:{result['message_ref']}" if when else result['message_ref']

    return send
