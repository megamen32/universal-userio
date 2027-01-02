"""Trusted Matrix connector for account-owned offline message history."""

from .adapters import MatrixChannelAdapter
from .stored_connector import make_server as _make_server
from .stored_connector import StoredConnector


class MatrixStoredConnector(StoredConnector):
    def capabilities(self):
        return ['channels.read', 'history', 'reply']

    def execute(self, request):
        if not isinstance(request, dict) or request.get('operation') != 'reply':
            return super().execute(request)
        from .account_connections import ConnectorSecrets
        from .channels.matrix import MatrixSender
        from .contracts import DeliveryNotSubmittedError

        request_id = request.get('request_id')
        def error(code, *, definite=True):
            result = {'code': code}
            if definite:
                result['effect'] = 'none'
            return {'version': 1, 'request_id': request_id, 'ok': False, 'error': result}

        target = request.get('input')
        if (type(request.get('version')) is not int or request['version'] != 1 or not isinstance(request_id, str) or not request_id
                or request.get('account_ref') != self.account_ref or not isinstance(target, dict)
                or set(target) != {'kind', 'conversation_id', 'peer_ref', 'text', 'reply_to', 'attachments'}
                or target.get('kind') != 'draft' or not isinstance(target.get('text'), str)
                or not target['text'] or not isinstance(target.get('conversation_id'), str)
                or not isinstance(target.get('peer_ref'), str) or not target['peer_ref']):
            return error('invalid_request')
        if target.get('reply_to') is not None or target.get('attachments') != []:
            return error('unsupported_operation')
        draft_id, separator, generation = request_id.rpartition(':')
        if not separator or not draft_id or not generation.isascii() or not generation.isdecimal():
            return error('invalid_request')
        chat = self.store.conversation(target['conversation_id'], user_id=self.user_id)
        account = next((a for a in self.store.accounts(user_id=self.user_id)
                        if a['id'] == self.account_ref and a['provider'] == 'matrix'
                        and a['enabled'] and 'reply' in a['capabilities']), None)
        if (not chat or not account or chat.get('account_ref') != self.account_ref
                or chat.get('peer_id') != target['peer_ref']
                or chat.get('source') not in ('matrix', self.account_ref)):
            return error('not_found')
        ref = str(account.get('credential_ref') or '')
        if not ref.startswith('connector:'):
            return error('forbidden')
        try:
            secret = ConnectorSecrets().load(ref, user_id=self.user_id, provider='matrix')
            if secret.get('account_id') != self.account_ref or secret.get('user_id') != self.user_id:
                return error('forbidden')
            from .rust_core_binding import native_matrix_text_sender_for, store_read_evaluator
            native_sender = native_matrix_text_sender_for(store_read_evaluator(self.store))
            sender = MatrixSender(str(secret.get('homeserver') or ''), str(secret.get('access_token') or ''),
                                  native_sender=native_sender)
        except Exception:
            return error('unavailable', definite=False)
        try:
            receipt = sender.send(room_id=target['peer_ref'], body=target['text'], request_id=draft_id)
        except DeliveryNotSubmittedError:
            return error('forbidden')
        except Exception:
            return error('unknown', definite=False)
        return {'version': 1, 'request_id': request_id, 'ok': True,
                'result': {'status': 'sent', 'peer_ref': target['peer_ref'], 'message_ref': receipt}}


def make_server(address, store, service, user_id, token):
    return _make_server(address, store, service, user_id, token,
                        provider='matrix', adapter=MatrixChannelAdapter)
