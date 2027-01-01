"""Account-bound approved SMS text dispatch."""
import hashlib

from .contracts import DeliveryNotSubmittedError


class SMSReplyConnector:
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
        chat = self.store.conversation(target['conversation_id'], user_id=self.user_id)
        account = next((a for a in self.store.accounts(user_id=self.user_id)
                        if a['id'] == self.account_ref and a['provider'] == 'sms'
                        and a['enabled'] and 'reply' in a['capabilities']), None)
        chat_account = str((chat or {}).get('account_ref') or '')
        # A legacy default-device conversation may still have the old empty
        # reference or its migrated canonical account identity.
        account_matches = (chat_account in ('', 'sms') if self.legacy
                           else chat_account == self.account_ref)
        if (not chat or chat['source'] != 'sms' or not account_matches
                or str(chat['sender']) != target['peer_ref']
                or str(chat.get('peer_id') or chat['sender']) != target['peer_ref']):
            return error('not_found')
        device_id = ''
        if self.legacy:
            # The default device: only through its explicitly enrolled 'sms' account.
            if (self.account_ref != 'sms' or not account
                    or account.get('credential_ref') != 'sms-native:default'
                    or self.user_id != self.service.sms_user_id):
                return error('forbidden')
        else:
            if not account or not self.account_ref.startswith('sms:'): return error('forbidden')
            ref = str(account.get('credential_ref') or '')
            if ref.startswith('sms-agent:'):
                device_id = ref.removeprefix('sms-agent:')
                if not device_id: return error('forbidden')
            elif ref != 'sms-native:default':
                return error('forbidden')
            if self.user_id != self.service.sms_user_id:
                prefix = 'user-' + hashlib.sha256(self.user_id.encode()).hexdigest()[:16] + '-'
                if not device_id.startswith(prefix) or self.account_ref != 'sms:' + device_id:
                    return error('forbidden')
        try:
            draft = self.store.draft(draft_id, user_id=self.user_id)
            state = self.store.draft_delivery_state(draft_id, user_id=self.user_id)
            if (draft.conversation_id != chat['id'] or draft.body != target['text']
                    or draft.status != 'sending' or state['generation'] != int(generation)
                    or self.service.sms_gateway is None):
                return error('forbidden')
        except Exception:
            return error('forbidden')
        try:
            receipt = self.service.sms_gateway.send(to=target['peer_ref'], body=draft.body,
                idempotency_key=draft.id, **({'device_id': device_id} if device_id else {}))
        except DeliveryNotSubmittedError:
            return error('forbidden')
        except Exception:
            return error('unknown', definite=False)
        if not isinstance(receipt, str) or not receipt.strip(): return error('unknown', definite=False)
        return {'version': 1, 'request_id': request_id, 'ok': True,
                'result': {'status': 'sent', 'peer_ref': target['peer_ref'], 'message_ref': receipt}}
