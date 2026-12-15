"""Trusted, account-bound v1 read endpoint over an existing offline adapter."""

import hmac
import json
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


class StoredConnector:
    def __init__(self, store, service, user_id, account_ref, provider, adapter):
        self.store, self.service, self.user_id = store, service, user_id
        self.account_ref, self.provider, self.adapter = account_ref, provider, adapter

    def capabilities(self):
        return ['channels.read', 'history']

    def execute(self, request):
        if not isinstance(request, dict) or request.get('account_ref') != self.account_ref:
            return {'version': 1, 'request_id': request.get('request_id') if isinstance(request, dict) else None,
                    'ok': False, 'error': {'code': 'not_found'}}
        return execute(self.store, self.service, self.user_id, request,
                       provider=self.provider, adapter=self.adapter)

def execute(store, service, user_id, request, *, provider, adapter):
    request_id = request.get('request_id') if isinstance(request, dict) else None

    def error(code):
        return {'version': 1, 'request_id': request_id, 'ok': False, 'error': {'code': code}}

    if (not isinstance(request, dict) or type(request.get('version')) is not int
            or request['version'] != 1 or not isinstance(request_id, str) or not request_id
            or not isinstance(request.get('operation'), str)
            or not isinstance(request.get('account_ref'), str) or not request['account_ref']
            or not isinstance(request.get('input'), dict)):
        return error('invalid_request')
    if request['operation'] not in {'channels.read', 'history'}:
        return error('unsupported_operation')
    inputs = request['input']
    if request['operation'] == 'history':
        if (set(inputs) != {'conversation_id', 'limit', 'cursor'}
                or not isinstance(inputs['conversation_id'], str) or not inputs['conversation_id']
                or type(inputs['limit']) is not int or not 1 <= inputs['limit'] <= 100
                or not isinstance(inputs['cursor'], str) or len(inputs['cursor']) > 1024):
            return error('invalid_request')
    elif (set(inputs) not in ({'chat_id'}, {'message_id'})
          or not all(isinstance(value, str) and value for value in inputs.values())):
        return error('invalid_request')
    account_ref = request['account_ref']
    accounts = store.accounts(user_id=user_id)
    if not any(a['id'] == account_ref and a['provider'] == provider
               and a['enabled'] and 'read' in a['capabilities'] for a in accounts):
        return error('not_found')
    try:
        if request['operation'] == 'history':
            from .contracts import UserPrincipal
            from .messenger import Messenger
            chat = store.conversation(inputs['conversation_id'], user_id=user_id)
            if not chat or chat.get('account_ref') != account_ref or not adapter(store, service, user_id)._matches(str(chat['source'])):
                return error('not_found')
            principal = UserPrincipal(user_id, 'connector', 'user')
            result = Messenger(store, service, principal)._stored_history(account_ref, chat,
                                             limit=inputs['limit'], cursor=inputs['cursor'])
            return {'version': 1, 'request_id': request_id, 'ok': True, 'result': result}
        result = adapter(store, service, user_id).read(**inputs)
        chat = result.get('chat')
        if chat is None:
            chat = store.conversation(result['message']['conversation_id'], user_id=user_id)
        if not chat or chat.get('account_ref') != account_ref:
            return error('not_found')
    except KeyError:
        return error('not_found')
    except ValueError:
        return error('invalid_request')
    except Exception:
        return error('unavailable')
    return {'version': 1, 'request_id': request_id, 'ok': True, 'result': result}


def make_server(address, store, service, user_id, token, *, provider, adapter):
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
                    self.reply(200, {'version': 1, 'capabilities': ['channels.read', 'history']})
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
            self.reply(200, execute(store, service, user_id, request, provider=provider, adapter=adapter))

    return ThreadingHTTPServer(address, Handler)
