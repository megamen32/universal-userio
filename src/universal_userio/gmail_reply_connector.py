"""Account-bound approved Gmail text replies."""
from .contracts import DeliveryNotSubmittedError


# REMOVE_AFTER 2027-01-31: retire the separate Python draft reply adapter after the registered
# mail connector owns approved generation, account/peer/reply-header binding and delivery evidence.
class GmailReplyConnector:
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
                        if a['id'] == self.account_ref and a['provider'] == 'gmail'
                        and a['enabled'] and 'reply' in a['capabilities']), None)
        if not account or not chat:
            return error('not_found')
        source = str(chat['source'])
        alias = 'gmail' if source == 'gmail' else source.removeprefix('gmail:') if source.startswith('gmail:') else ''
        peer = str(chat.get('peer_id') or chat['sender'])
        if (not alias or account['credential_ref'] != 'himalaya:' + alias
                or str(chat.get('account_ref') or '') not in ('', alias, self.account_ref)
                or peer != target['peer_ref'] or peer != str(chat['sender'])):
            return error('not_found')
        try:
            draft = self.store.draft(draft_id, user_id=self.user_id)
            state = self.store.draft_delivery_state(draft_id, user_id=self.user_id)
            if (draft.conversation_id != chat['id'] or draft.body != target['text']
                    or draft.status != 'sending' or state['generation'] != int(generation)):
                return error('forbidden')
            if self.service.gmail_outbox is None:
                return error('forbidden')
            args = {'account': alias, 'sender': str(account['display_name']), 'recipient': peer,
                    'body': draft.body, 'draft_id': draft.id}
            messages = list(chat['messages'])
            if messages:
                send = lambda: self.service.gmail_outbox.send_reply(message_id=str(messages[-1]['message_id']), **args)
            else:
                send = lambda: self.service.gmail_outbox.send_message(message_id='', in_reply_to='',
                    subject=self.service._first_contact_subject(draft.body), **args)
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
                'result': {'status': 'sent', 'peer_ref': peer, 'message_ref': receipt}}
