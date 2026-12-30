"""Owned binding of an account or route to the service's configured outbox.

The binding is declared once, when the account is enrolled or the service
starts (see account_binding). Approval only selects it; nothing here builds a
connector for one request.
"""


class OutboxReplyConnector:
    """Deliver an approved draft through the service's configured outbox."""

    def __init__(self, service):
        self.service = service
        self._pending = {}

    def capabilities(self):
        return ['reply']

    def hold(self, request_id, send):
        self._pending[request_id] = send

    def execute(self, request):
        send = self._pending.pop(request['request_id'], None)
        if send is None:
            return {'version': 1, 'request_id': request['request_id'], 'ok': False,
                    'error': {'code': 'invalid_request', 'effect': 'none'}}
        receipt = send()
        return {'version': 1, 'request_id': request['request_id'], 'ok': True,
                'result': {'status': 'sent', 'peer_ref': request['input']['peer_ref'],
                           'message_ref': receipt}}


def outbox_send(self, conversation, draft, user_id, scheduled):
    """Validate the draft for its outbox and return the single send it allows."""
    from functools import partial
    from .service import DeliveryUnavailableError, _outbox_reply_capable
    source = conversation['source']
    if scheduled or self._store.draft_attachment_snapshot(draft.id, user_id=user_id):
        raise ValueError('connector_unavailable')
    if source == 'matrix' or source.startswith('matrix:'):
        raise DeliveryUnavailableError('Matrix connected account is unavailable')
    if source=='yandex':
        raise DeliveryUnavailableError('Yandex connected account is unavailable')
    if source=='vk' and str(conversation.get('account_ref') or '').startswith('vk:'):
        raise DeliveryUnavailableError('VK connected account is unavailable')
    if source=='dion':
        raise DeliveryUnavailableError('Dion connected account is unavailable')
    if source == "gmail" or source.startswith("gmail:"):
        raise DeliveryUnavailableError("Gmail account is not configured or does not match source")
    elif str(conversation["source"]).startswith("chatgpt"):
        raise DeliveryUnavailableError("ChatGPT connected account is unavailable")
    elif conversation["source"] == "sms":
        raise DeliveryUnavailableError('SMS account is unavailable')
    elif conversation["source"] == "telegram" and self.telegram_outbox is not None:
        chat_id = str(conversation.get("peer_id") or "")
        account_ref = str(conversation.get("account_ref") or "")
        # The store pins each personal Telegram account to its own
        # connector slot. Send it along so the connector routes by exact
        # identity and can name the real reason for an offline account.
        slot = ""
        if account_ref:
            account = next((item for item in self._store.accounts(user_id=user_id)
                            if str(item["id"]) == account_ref), None)
            ref = str((account or {}).get("credential_ref") or "")
            if ref.startswith("telegram-qr:"):
                slot = ref.partition(":")[2]
        prepare = getattr(self.telegram_outbox, "prepare_reply", None)
        anchor = self._store.draft_reply_anchor(draft.id, user_id=user_id)
        if callable(prepare):
            scoped = getattr(self.telegram_outbox, "source_bound_pair", None)
            if callable(scoped) and scoped(account_ref, chat_id):
                if not anchor:
                    # The relay route is a source-bound reply route: it can
                    # only deliver an approved source-bound reply. A plain
                    # message must never be bound to the latest message.
                    raise DeliveryUnavailableError(
                        "This route sends source-bound replies only; prepare an explicit reply anchor",
                        code="relay_requires_reply_anchor")
            elif anchor:
                # The bridge hands every other pair to a path that cannot
                # carry the anchor, so it must fail loudly instead of
                # sending the message without it.
                raise DeliveryUnavailableError(
                    "This delivery route cannot carry the approved reply anchor",
                    code="reply_anchor_unsupported")
            send = prepare(chat=str(conversation["sender"]), chat_id=chat_id,
                body=draft.body, draft_id=draft.id, user_id=user_id,
                conversation_id=draft.conversation_id, slot=slot,
                account_ref=account_ref)
        else:
            send_kwargs = {
                'chat': str(conversation["sender"]), 'chat_id': chat_id,
                'body': draft.body, 'draft_id': draft.id,
                'account_ref': account_ref, 'slot': slot,
            }
            if anchor:
                if not _outbox_reply_capable(self.telegram_outbox):
                    raise DeliveryUnavailableError(
                        "This delivery route cannot carry the approved reply anchor",
                        code="reply_anchor_unsupported")
                send_kwargs['reply_to'] = {
                    'message_id': str(anchor.get('provider_message_id') or ''),
                    'expected_text': str(anchor.get('expected_text') or ''),
                    'thread_id': str(anchor.get('thread_id') or ''),
                }
            send = partial(self.telegram_outbox.send_reply, **send_kwargs)
    elif conversation["source"] == "whatsapp" and self.whatsapp_outbox is not None:
        account_ref=str(conversation.get('account_ref') or '')
        personal=':account-' in account_ref
        if personal and not any(a['id']==account_ref and a['enabled'] and 'reply' in a['capabilities']
                and str(a['credential_ref']).startswith('whatsapp-qr:') for a in self._store.accounts(user_id=user_id)):
            raise DeliveryUnavailableError('Ваш аккаунт WhatsApp недоступен для отправки')
        send = partial(self.whatsapp_outbox.send,
            chat_id=str(conversation.get('peer_id') or conversation["sender"]), text=draft.body,
            **({'user_id':user_id,'account_ref':account_ref,
                'attempt_id':draft.id} if personal else {})
        )
    else:
        send = partial(self._outbox.send_reply,
            route_id=str(conversation["route_id"]), conversation_id=draft.conversation_id,
            draft_id=draft.id, body=draft.body,
        )
    return send


def prepare_local(self, conversation, draft, user_id, scheduled):
    """Dispatch through the outbox binding declared for this account or route."""
    from .service import DeliveryUnavailableError
    from .connector_contract import ConnectorError
    from .contracts import DeliveryNotSubmittedError
    registry = getattr(self, 'connector_registry', None)
    account_ref = str(conversation.get('account_ref') or '') if hasattr(conversation, 'get') else ''
    source = str(conversation.get('source') or '') if hasattr(conversation, 'get') else ''
    if not account_ref and (source in {'sms', 'whatsapp', 'max', 'telegram', 'matrix'}
                            or source.startswith(('chatgpt:', 'matrix:'))):
        raise DeliveryUnavailableError('account connector binding is required')
    binding = None if registry is None else (
        registry.bound(user_id, account_ref, 'outbox') if account_ref else registry.route_outbox)
    if binding is None:
        if hasattr(conversation, 'get'):
            # Name the exact reason when the source is known to be unavailable.
            outbox_send(self, conversation, draft, user_id, scheduled)
        raise DeliveryUnavailableError('account connector binding is required')
    key = account_ref or str(conversation['source'])
    send = outbox_send(self, conversation, draft, user_id, scheduled)
    target = {'kind': 'draft', 'conversation_id': draft.conversation_id,
              'peer_ref': str(conversation.get('peer_id') or conversation['sender']),
              'text': draft.body, 'reply_to': None, 'attachments': []}

    def dispatch():
        binding.hold(draft.id, send)
        try:
            return registry.execute(user_id, key, 'reply', target,
                request_id=draft.id, connector=binding)['message_ref']
        except ConnectorError as error:
            if error.effect == 'none':
                raise DeliveryNotSubmittedError('connector refused before submission') from None
            raise
    return dispatch
