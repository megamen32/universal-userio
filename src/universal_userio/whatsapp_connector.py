"""Trusted, account-bound v1 read endpoint over the existing offline adapter."""

import hmac
import json
import os
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from .adapters import WhatsAppChannelAdapter


def execute(store, service, user_id, request):
    request_id = request.get('request_id') if isinstance(request, dict) else None

    def error(code):
        return {'version': 1, 'request_id': request_id, 'ok': False, 'error': {'code': code}}

    if (not isinstance(request, dict) or type(request.get('version')) is not int
            or request['version'] != 1 or not isinstance(request_id, str) or not request_id
            or not isinstance(request.get('operation'), str)
            or not isinstance(request.get('account_ref'), str) or not request['account_ref']
            or not isinstance(request.get('input'), dict)):
        return error('invalid_request')
    if request['operation'] != 'channels.read':
        return error('unsupported_operation')
    inputs = request['input']
    if (set(inputs) not in ({'chat_id'}, {'message_id'})
            or not all(isinstance(value, str) and value for value in inputs.values())):
        return error('invalid_request')
    account_ref = request['account_ref']
    accounts = store.accounts(user_id=user_id)
    if not any(a['id'] == account_ref and a['provider'] == 'whatsapp'
               and a['enabled'] and 'read' in a['capabilities'] for a in accounts):
        return error('not_found')
    try:
        result = WhatsAppChannelAdapter(store, service, user_id).read(**inputs)
        chat = result.get('chat')
        if chat is None:
            chat = store.conversation(result['message']['conversation_id'], user_id=user_id)
        if not chat or chat.get('account_ref') != account_ref:
            return error('not_found')
    except KeyError:
        return error('not_found')
    except Exception:
        return error('unavailable')
    return {'version': 1, 'request_id': request_id, 'ok': True, 'result': result}


def make_server(address, store, service, user_id, token):
    if not token:
        raise ValueError('trusted token required')
    if address[0] != '127.0.0.1':
        raise ValueError('connector must bind to loopback')

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def reply(self, status, body):
            data = json.dumps(body, ensure_ascii=False).encode()
            self.send_response(status)
            self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def authorized(self):
            if not hmac.compare_digest(self.headers.get('Authorization', ''), 'Bearer ' + token):
                self.reply(401, {'error': 'unauthorized'})
                return False
            return True

        def do_GET(self):
            if self.authorized():
                if self.path == '/v1/capabilities':
                    self.reply(200, {'version': 1, 'capabilities': ['channels.read']})
                else:
                    self.reply(404, {'error': 'not_found'})

        def do_POST(self):
            if not self.authorized():
                return
            if self.path != '/v1/execute':
                return self.reply(404, {'error': 'not_found'})
            try:
                length = int(self.headers.get('Content-Length', '0'))
                if length < 1 or length > 65536:
                    raise ValueError('invalid length')
                request = json.loads(self.rfile.read(length))
            except (ValueError, UnicodeError):
                request = None
            self.reply(200, execute(store, service, user_id, request))

    return ThreadingHTTPServer(address, Handler)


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
