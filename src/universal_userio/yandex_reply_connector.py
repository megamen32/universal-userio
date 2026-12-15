"""Account-bound approved Yandex text replies."""
from .contracts import DeliveryNotSubmittedError
from .yandex.web import YandexWeb


class YandexReplyConnector:
    def __init__(self, store, service, user_id, account_ref):
        self.store, self.service, self.user_id, self.account_ref = store, service, user_id, account_ref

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
        chat = self.store.conversation(target['conversation_id'], user_id=self.user_id)
        account = next((a for a in self.store.accounts(user_id=self.user_id)
                        if a['id'] == self.account_ref and a['provider'] == 'yandex'
                        and a['enabled'] and 'reply' in a['capabilities']), None)
        if not account or not chat or chat['account_ref'] != self.account_ref or chat['source'] != 'yandex' or chat['peer_id'] != target['peer_ref']:
            return error('not_found')
        try:
            draft = self.store.draft(draft_id, user_id=self.user_id)
            state = self.store.draft_delivery_state(draft_id, user_id=self.user_id)
            if (draft.conversation_id != chat['id'] or draft.body != target['text']
                    or draft.status != 'sending' or state['generation'] != int(generation)):
                return error('forbidden')
            web = YandexWeb(self.service, self.user_id)
            secret = web.account(self.account_ref, write=True)
            if secret.get('account_id') != self.account_ref or secret.get('user_id') != self.user_id:
                return error('forbidden')
            send = web.prepare(chat, draft)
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
                'result': {'status': 'sent', 'peer_ref': chat['peer_id'], 'message_ref': receipt}}
