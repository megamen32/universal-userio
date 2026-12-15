"""Account-bound approved ChatGPT text replies."""
from functools import partial

from .contracts import DeliveryNotSubmittedError


class ChatGPTReplyConnector:
    def __init__(self, store, service, user_id, account_ref, *, legacy=False):
        self.store, self.service, self.user_id, self.account_ref = store, service, user_id, account_ref
        self.legacy = legacy

    def capabilities(self):
        return ['reply']

    def execute(self, request):
        request_id = request.get('request_id') if isinstance(request, dict) else None
        def error(code, definite=True):
            return {'version': 1, 'request_id': request_id, 'ok': False,
                    'error': {'code': code, **({'effect': 'none'} if definite else {})}}
        target = request.get('input') if isinstance(request, dict) else None
        if (not isinstance(request, dict) or type(request.get('version')) is not int or request['version'] != 1
                or request.get('operation') != 'reply' or request.get('account_ref') != self.account_ref
                or not isinstance(request_id, str) or not isinstance(target, dict)
                or set(target) != {'kind', 'conversation_id', 'peer_ref', 'text', 'reply_to', 'attachments'}
                or target.get('kind') != 'draft' or not isinstance(target.get('text'), str)):
            return error('invalid_request')
        if target['reply_to'] is not None or target['attachments'] != []:
            return error('unsupported_operation')
        draft_id, sep, generation = request_id.rpartition(':')
        if not sep or not draft_id or not generation.isascii() or not generation.isdecimal():
            return error('invalid_request')
        account = next((a for a in self.store.accounts(user_id=self.user_id)
                        if a['id'] == self.account_ref and a['provider'] == 'chatgpt'
                        and a['enabled'] and 'reply' in a['capabilities']), None)
        chat = self.store.conversation(target['conversation_id'], user_id=self.user_id)
        slug = self.account_ref.removeprefix('chatgpt:') if self.account_ref != 'chatgpt' else ''
        if ((not account and not self.legacy) or not chat or chat['source'] != self.account_ref
                or str(chat.get('account_ref') or '') not in ('', self.account_ref)
                or str(chat['sender']) != target['peer_ref']
                or str(chat.get('peer_id') or chat['sender']) != target['peer_ref']):
            return error('not_found')
        try:
            draft = self.store.draft(draft_id, user_id=self.user_id)
            state = self.store.draft_delivery_state(draft_id, user_id=self.user_id)
            if (draft.conversation_id != chat['id'] or draft.body != target['text']
                    or draft.status != 'sending' or state['generation'] != int(generation)):
                return error('forbidden')
            if self.service.chatgpt_outbox is not None:
                principal = self.store.user(self.user_id)
                if principal is None: return error('forbidden')
                send = partial(self.service.chatgpt_outbox.send_reply, chat_ref=target['peer_ref'],
                    draft_id=draft.id, body=draft.body, account_ref=slug, user=principal.username,
                    agent_fallback=partial(self.service._chatgpt_agent_fallback, user=principal.username))
            else:
                method = getattr(self.service._outbox, 'send_chatgpt_reply', None)
                if not callable(method): return error('forbidden')
                send = partial(method, chat_ref=target['peer_ref'], draft_id=draft.id, body=draft.body)
        except Exception:
            return error('forbidden')
        try:
            receipt = send()
        except DeliveryNotSubmittedError:
            return error('forbidden')
        except Exception:
            return error('unknown', definite=False)
        if not isinstance(receipt, str) or not receipt.strip():
            return error('unknown', definite=False)
        return {'version': 1, 'request_id': request_id, 'ok': True,
                'result': {'status': 'sent', 'peer_ref': target['peer_ref'], 'message_ref': receipt}}
