"""Trusted connector registrations and the version-one read wire protocol."""
from __future__ import annotations

import json
import os
from pathlib import Path
import urllib.error
import urllib.request
import urllib.parse
import uuid


class ConnectorError(ValueError):
    pass


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


class HttpConnector:
    def __init__(self, base_url, *, token=None, token_file=None, timeout=5):
        parsed = urllib.parse.urlsplit(base_url)
        if parsed.scheme not in {'http', 'https'} or not parsed.hostname or parsed.username or parsed.password or parsed.query or parsed.fragment:
            raise ValueError('invalid connector URL')
        self.base_url = base_url.rstrip('/')
        if bool(token) == bool(token_file):
            raise ValueError('connector token required')
        self._token = token
        self._token_file = token_file
        self.timeout = timeout

    def _request(self, path, body=None):
        try:
            token = self._token if self._token is not None else Path(self._token_file).read_text().strip()
        except (OSError, UnicodeError):
            raise ConnectorError('unavailable') from None
        if not isinstance(token, str) or not token or any(c.isspace() for c in token):
            raise ConnectorError('unavailable')
        try:
            request = urllib.request.Request(self.base_url + path,
                data=None if body is None else json.dumps(body).encode(),
                headers={'Content-Type': 'application/json', 'Authorization': 'Bearer ' + token})
            with urllib.request.build_opener(_NoRedirect()).open(request, timeout=self.timeout) as response:
                raw = response.read(2_000_001)
            if len(raw) > 2_000_000:
                raise ConnectorError('unavailable')
            return json.loads(raw)
        except (OSError, ValueError, urllib.error.URLError):
            raise ConnectorError('unknown' if body is not None else 'unavailable') from None

    def capabilities(self):
        response = self._request('/v1/capabilities')
        if not isinstance(response, dict) or type(response.get('version')) is not int or response['version'] != 1 or not isinstance(response.get('capabilities'), list) or any(not isinstance(item, str) for item in response['capabilities']):
            raise ConnectorError('unavailable')
        return response['capabilities']

    def execute(self, request):
        return self._request('/v1/execute', request)


class ConnectorRegistry:
    """Only application configuration may create registrations, never MCP input."""
    def __init__(self, registrations):
        self.registrations = {key: tuple(value) for key, value in registrations.items()}

    @classmethod
    def from_environment(cls):
        entries = json.loads(os.environ.get('USERIO_CONNECTORS_V1', '[]'))
        if not isinstance(entries, list):
            raise ValueError('invalid connector configuration')
        registrations = {}
        for entry in entries:
            if not isinstance(entry, dict) or set(entry) != {'user_id', 'account_ref', 'url', 'token_file'} or any(not isinstance(value, str) or not value for value in entry.values()):
                raise ValueError('invalid connector configuration')
            key = (entry['user_id'], entry['account_ref'])
            registrations.setdefault(key, []).append(HttpConnector(entry['url'], token_file=entry['token_file']))
        return cls(registrations)

    def has_account(self, user_id, account_ref):
        return (user_id, account_ref) in self.registrations

    def read(self, user_id, account_ref, target):
        candidates = self.registrations[(user_id, account_ref)]
        if len(candidates) != 1:
            raise ConnectorError('invalid_request')
        connector = candidates[0]
        if 'channels.read' not in connector.capabilities():
            raise ConnectorError('unsupported_operation')
        request = {'version': 1, 'request_id': uuid.uuid4().hex, 'operation': 'channels.read',
                   'account_ref': account_ref, 'input': target}
        response = connector.execute(request)
        if not isinstance(response, dict) or type(response.get('version')) is not int or response['version'] != 1 or response.get('request_id') != request['request_id'] or type(response.get('ok')) is not bool:
            raise ConnectorError('unknown')
        if not response['ok']:
            error = response.get('error')
            code = error.get('code') if isinstance(error, dict) else None
            raise ConnectorError(code if code in {'unsupported_operation', 'invalid_request', 'forbidden', 'not_found', 'unavailable', 'unknown'} else 'unknown')
        result = response.get('result')
        key = 'chat' if 'chat_id' in target else 'message'
        if not isinstance(result, dict) or set(result) != {key} or not isinstance(result[key], dict):
            raise ConnectorError('unknown')
        return result


def configured_read(store, service, principal, arguments):
    """Return None for a legacy local route; authorize before discovery or dispatch."""
    registry = getattr(service, 'connector_registry', None)
    if registry is None or not registry.registrations:
        return None
    chat_id, message_id = arguments.get('chat_id'), arguments.get('message_id')
    if bool(chat_id) == bool(message_id):
        raise ValueError('exact_chat_or_message_required')
    if chat_id:
        conversation = store.conversation(str(chat_id), user_id=principal.user_id)
    else:
        message = store.message(str(message_id), user_id=principal.user_id)
        conversation = store.conversation(str(message['conversation_id']), user_id=principal.user_id) if message else None
    if not conversation:
        raise KeyError('chat_not_found')
    account_ref = conversation.get('account_ref') or ''
    if not registry.has_account(principal.user_id, account_ref):
        return None
    if arguments.get('channel') and arguments['channel'] != conversation['source']:
        raise KeyError('chat_not_found')
    account = next((a for a in store.accounts(user_id=principal.user_id) if a['id'] == account_ref), None)
    if not account or not account['enabled'] or 'read' not in account['capabilities'] or not store.capability_enabled('read', user_id=principal.user_id):
        raise PermissionError('forbidden')
    if principal.messenger_grants is not None:
        from .scoped_permissions import grant_for
        if grant_for(principal, account_ref, str(conversation['id'])) is None:
            raise PermissionError('forbidden')
    ignored = arguments.get('ignored_chats', [])
    if not isinstance(ignored, list) or len(ignored) > 100 or any(not isinstance(x, str) for x in ignored):
        raise ValueError('invalid_ignored_chats')
    if conversation['id'] in ignored:
        raise KeyError('chat_not_found')
    if 'include_images' in arguments and type(arguments['include_images']) is not bool:
        raise ValueError('invalid_request')
    if arguments.get('before_id') is not None:
        raise ValueError('unsupported_operation')
    limit = arguments.get('history_limit')
    if limit is not None and (type(limit) is not int or not 1 <= limit <= 100):
        raise ValueError('invalid_request')
    target = {'chat_id': str(chat_id)} if chat_id else {'message_id': str(message_id)}
    result = registry.read(principal.user_id, account_ref, target)
    if limit is not None and 'chat' in result and isinstance(result['chat'].get('messages'), list):
        result['chat']['messages'] = result['chat']['messages'][-limit:]
    return result
