"""Trusted WhatsApp connector over the existing offline adapter."""

import os

from .adapters import WhatsAppChannelAdapter
from . import stored_connector


class WhatsAppReplyConnector(stored_connector.StoredConnector):
    def capabilities(self):
        return ['channels.read', 'reply']

    def execute(self, request):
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
                or not target['text'] or not isinstance(target.get('conversation_id'), str)
                or not isinstance(target.get('peer_ref'), str) or not target['peer_ref']):
            return error('invalid_request')
        if target['reply_to'] is not None or target['attachments'] != []:
            return error('unsupported_operation')
        draft_id, separator, generation = request_id.rpartition(':')
        if not separator or not draft_id or not generation.isascii() or not generation.isdecimal():
            return error('invalid_request')
        chat = self.store.conversation(target['conversation_id'], user_id=self.user_id)
        account = next((a for a in self.store.accounts(user_id=self.user_id)
                        if a['id'] == self.account_ref and a['provider'] == 'whatsapp'
                        and a['enabled'] and 'reply' in a['capabilities']), None)
        if (not chat or not account or chat.get('account_ref') != self.account_ref
                or chat.get('peer_id') != target['peer_ref'] or chat.get('source') != 'whatsapp'):
            return error('not_found')
        bridge = self.service.whatsapp_outbox
        if bridge is None:
            return error('unavailable')
        try:
            receipt = bridge.send(chat_id=target['peer_ref'], text=target['text'],
                                  user_id=self.user_id, account_ref=self.account_ref, attempt_id=request_id)
        except Exception:
            return error('unknown', definite=False)
        if not isinstance(receipt, str) or not receipt.strip():
            return error('unknown', definite=False)
        return {'version': 1, 'request_id': request_id, 'ok': True,
                'result': {'status': 'sent', 'peer_ref': target['peer_ref'], 'message_ref': receipt}}


def execute(store, service, user_id, request):
    return stored_connector.execute(store, service, user_id, request,
                                    provider='whatsapp', adapter=WhatsAppChannelAdapter)


def make_server(address, store, service, user_id, token):
    return stored_connector.make_server(address, store, service, user_id, token,
                                        provider='whatsapp', adapter=WhatsAppChannelAdapter)


def main():
    from .service import UserIOService
    from .store import SQLiteUserIOStore

    path = os.environ.get('USERIO_DB_PATH', '')
    token = os.environ.get('USERIO_API_TOKEN', '')
    if not path or not os.path.isfile(path) or not token:
        raise ValueError('existing USERIO_DB_PATH and USERIO_API_TOKEN required')
    store = SQLiteUserIOStore(path)
    service = UserIOService(store, None, None)
    server = make_server(('127.0.0.1', int(os.environ.get('USERIO_WHATSAPP_CONNECTOR_PORT', '0'))),
                         store, service, store.owner().user_id, token)
    try:
        server.serve_forever()
    finally:
        server.server_close()


if __name__ == '__main__':
    main()
