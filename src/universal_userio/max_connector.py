"""Account-bound MAX connector using the existing client and delivery journal."""
import hashlib

from .stored_connector import StoredConnector


class MaxReplyConnector(StoredConnector):
    def capabilities(self):
        return ['channels.read', 'history', 'history.refresh', 'reply']

    def execute(self, request):
        if isinstance(request, dict) and request.get('operation') == 'history.refresh':
            request_id = request.get('request_id')
            target = request.get('input')
            def error(code):
                return {'version':1, 'request_id':request_id, 'ok':False, 'error':{'code':code}}
            if (type(request.get('version')) is not int or request['version'] != 1
                    or not isinstance(request_id, str) or not request_id
                    or request.get('account_ref') != self.account_ref or not isinstance(target, dict)
                    or set(target) != {'conversation_id','limit','cursor'}
                    or type(target['limit']) is not int or not 1 <= target['limit'] <= 100
                    or not isinstance(target['cursor'], str) or len(target['cursor']) > 1024):
                return error('invalid_request')
            chat = self.store.conversation(target['conversation_id'], user_id=self.user_id)
            account = next((a for a in self.store.accounts(user_id=self.user_id)
                if a['id'] == self.account_ref and a['provider'] == 'max'
                and a['enabled'] and 'read' in a['capabilities']), None)
            if not chat or not account or chat.get('account_ref') != self.account_ref or chat.get('source') != 'max':
                return error('not_found')
            from .messenger_max import MaxMessengerProvider
            provider = MaxMessengerProvider(self.service)
            provider.account_ref = self.account_ref
            provider.authorized_user = self.user_id
            provider.client = self.service.max_client_for(chat, self.user_id)
            if provider.authentication_required:
                from .contracts import ProviderAuthenticationRequiredError
                raise ProviderAuthenticationRequiredError('max')
            page = provider.history(peer_id=chat['peer_id'], conversation_id=chat['id'],
                                    limit=target['limit'], cursor=target['cursor'])
            return {'version':1, 'request_id':request_id, 'ok':True, 'result':page}
        if not isinstance(request, dict) or request.get('operation') != 'reply':
            return super().execute(request)
        request_id = request.get('request_id')
        def error(code, definite=True):
            detail = {'code': code}
            if definite:
                detail['effect'] = 'none'
            return {'version': 1, 'request_id': request_id, 'ok': False, 'error': detail}
        target = request.get('input')
        if (type(request.get('version')) is not int or request['version'] != 1
                or not isinstance(request_id, str) or not request_id
                or request.get('account_ref') != self.account_ref or not isinstance(target, dict)
                or set(target) != {'kind', 'conversation_id', 'peer_ref', 'text', 'reply_to', 'attachments'}
                or target.get('kind') != 'draft' or not isinstance(target.get('text'), str)
                or not isinstance(target.get('conversation_id'), str)
                or not isinstance(target.get('peer_ref'), str) or not target['peer_ref']):
            return error('invalid_request')
        if target['reply_to'] is not None or not isinstance(target['attachments'], list):
            return error('unsupported_operation')
        draft_id, separator, generation = request_id.rpartition(':')
        if not separator or not draft_id or not generation.isascii() or not generation.isdecimal():
            return error('invalid_request')
        chat = self.store.conversation(target['conversation_id'], user_id=self.user_id)
        account = next((a for a in self.store.accounts(user_id=self.user_id)
            if a['id'] == self.account_ref and a['provider'] == 'max'
            and a['enabled'] and 'reply' in a['capabilities']), None)
        if (not chat or not account or chat.get('account_ref') != self.account_ref
                or chat.get('peer_id') != target['peer_ref'] or chat.get('source') != 'max'):
            return error('not_found')
        try:
            draft = self.store.draft(draft_id, user_id=self.user_id)
            state = self.store.draft_delivery_state(draft_id, user_id=self.user_id)
            if (draft.conversation_id != chat['id'] or draft.body != target['text']
                    or draft.status != 'sending' or state['generation'] != int(generation)):
                return error('forbidden')
            client = self.service.max_client_for(chat, self.user_id)
            from .max_web import MaxWeb
            files = MaxWeb(self.service, self.user_id)
            file = files.for_draft(draft_id, chat)
            if (not target['text'] and not file) or (target['attachments'] and not file):
                return error('unsupported_operation')
            cid = int(hashlib.sha256(draft_id.encode()).hexdigest()[:13], 16)
            if not file:
                self.store.pin_native_delivery_request(draft_id, user_id=self.user_id, source='max',
                    account_ref=self.account_ref, peer_id=target['peer_ref'], native_id=str(cid))
        except Exception:
            return error('forbidden')
        receipt = (files.send_file(client, chat, draft, file) if file else
                   client.send(chat_id=target['peer_ref'], text=target['text'], cid=cid))
        receipt = receipt.get('message_id') or receipt.get('receipt') if isinstance(receipt, dict) else receipt
        if not isinstance(receipt, str) or not receipt.strip():
            return error('unknown', definite=False)
        return {'version': 1, 'request_id': request_id, 'ok': True,
                'result': {'status': 'sent', 'peer_ref': target['peer_ref'], 'message_ref': receipt}}
