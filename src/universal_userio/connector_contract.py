"""Trusted connector registrations and the version-one read wire protocol."""
from __future__ import annotations

import base64
import json
import os
import re
from pathlib import Path
import urllib.error
import urllib.request
import urllib.parse
import uuid

from .rust_core_binding import CoreBindingError, configured_read_evaluator, evaluate_result, valid_read

DEFAULT_HTTP_BYTES = 2 * 1024 * 1024
MAX_HTTP_BYTES = 20 * 1024 * 1024

def http_download_policy(max_bytes=DEFAULT_HTTP_BYTES, max_index=99):
    if type(max_bytes) is not int or not 0 < max_bytes <= MAX_HTTP_BYTES or type(max_index) is not int or not 0 <= max_index <= 99:
        raise ValueError('invalid_http_download_policy')
    return max_bytes, max_index


class ConnectorError(ValueError):
    def __init__(self, code, effect='unknown', *, rpc_error=None, reason=None):
        super().__init__(code)
        self.effect = effect
        self.rpc_error = rpc_error
        self.reason = reason


_READ_REFUSALS = ('unsupported_operation', 'invalid_request', 'forbidden', 'not_found')
_READ_CODES = _READ_REFUSALS + ('unavailable', 'unknown')


def _normalized_read_error(code, effect, *, evaluator=None):
    """Only the V1 declared execute-error fields, never raw provider details."""
    # Capture typed lexical values only; unknown shape has no recognized code.
    code = code if type(code) is str else None
    effect = effect if type(effect) is str else None
    if evaluator is not None:
        try:
            result = evaluate_result(evaluator, 'read.normalize_error', {'code':code,'effect':effect})
            if (type(result) is dict and set(result) == {'code','effect'}
                    and type(result['code']) is str and result['code'] in _READ_CODES
                    and result['code'] in (code, 'unknown')
                    and type(result['effect']) is str and result['effect'] in ('none','unknown')
                    and (result['effect'] != 'none' or (effect == 'none' and result['code'] in _READ_REFUSALS))):
                return result['code'], result['effect']
        except CoreBindingError:
            pass
        return 'unknown', 'unknown'
    # REMOVE_AFTER 2027-02-21: retire only the Python read error reference after
    # compiled normalization parity; keep selection/auth/transport and mutation semantics.
    return (code if code in _READ_CODES else 'unknown',
            'none' if effect == 'none' and code in _READ_REFUSALS else 'unknown')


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

    def _request(self, path, body=None, *, download_limit=None):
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
            limit = 4 * (((download_limit or DEFAULT_HTTP_BYTES) + 2) // 3) + 65536 if body and body.get('operation') == 'download' else 2_000_000
            operation = body.get('operation') if body else None
            # A reply can spend STORED_READ_BUDGET (4 s) finding the peer before it sends.
            floor = 120 if operation in ('schedule','media_send','group_create','set_profile','set_showcase') else 30 if operation == 'reply' else 0
            timeout = max(self.timeout, floor)
            with urllib.request.build_opener(_NoRedirect()).open(request, timeout=timeout) as response:
                raw = response.read(limit + 1)
            if len(raw) > limit:
                raise ConnectorError('unavailable')
            return json.loads(raw)
        except urllib.error.HTTPError as error:
            if body is None and error.code in (401, 403):
                raise ConnectorError('forbidden') from None
            raise ConnectorError('unknown' if body is not None else 'unavailable') from None
        except (OSError, ValueError, urllib.error.URLError):
            raise ConnectorError('unknown' if body is not None else 'unavailable') from None

    def capabilities(self):
        response = self._request('/v1/capabilities')
        if not isinstance(response, dict) or type(response.get('version')) is not int or response['version'] != 1 or not isinstance(response.get('capabilities'), list) or any(not isinstance(item, str) for item in response['capabilities']):
            raise ConnectorError('unavailable')
        return response['capabilities']

    def execute(self, request):
        return self._request('/v1/execute', request)

    def execute_http_download(self, request, max_bytes):
        return self._request('/v1/execute', request, download_limit=max_bytes)

    def prepare_button_click(self, *, account_ref, peer_id, message_id, row, column, button_text):
        result = self._request('/button/prepare', {
            'account_id': account_ref, 'peer_id': peer_id, 'message_id': message_id,
            'row': row, 'column': column, 'button_text': button_text,
        })
        if (not isinstance(result, dict) or result.get('ok') is not True
                or result.get('account_id') != account_ref
                or str(result.get('peer_id')) != peer_id
                or str(result.get('message_id')) != message_id
                or result.get('button_text') != button_text
                or not isinstance(result.get('callback_data_base64'), str)
                or not result['callback_data_base64']):
            raise ConnectorError('forbidden', effect='none')
        return result


class ConnectorRegistry:
    """Only application configuration may create registrations, never MCP input."""
    def __init__(self, registrations, *, read_evaluator=None):
        self._read_evaluator = read_evaluator
        self.registrations = {key: tuple(value) for key, value in registrations.items()}
        self.linked = None  # (user_id, account_ref) -> connector of a connected account link
        self.local_media_factories = {}
        self.local_history_factories = {}
        self.local_messenger_factories = {}
        self.http_file_send_policies = {}
        self.draft_upload_factories = {}

    @property
    def read_evaluator(self):
        return self._read_evaluator

    def http_file_send_mode(self, user_id, account_ref, conversation):
        if self.has_account(user_id, account_ref):
            advertised = self.advertised(user_id, account_ref)
            counts = [sum(op in caps for _, caps in advertised) for op in ('file_upload', 'file')]
            if counts == [1, 1]:
                return 'messenger'
            if any(counts):
                raise ConnectorError('unsupported_operation')
            if (conversation.get('source') in self.draft_upload_factories
                    and sum('reply' in caps for _, caps in advertised) == 1):
                return 'draft'
            return 'disabled'
        policy = self.http_file_send_policies.get(conversation.get('source'))
        return policy(user_id, account_ref, conversation) if policy else None

    # REMOVE_AFTER 2027-01-17: remove unregistered local messenger action selection, including
    # injected direct providers; expose each owned provider's actions through registered capabilities.
    def select_local_messenger(self, user_id, account_ref, account, injected=None):
        if self.has_account(user_id, account_ref):
            return None
        factory = self.local_messenger_factories.get(account['provider'])
        return factory(user_id, account_ref, account, injected) if factory else injected

    # REMOVE_AFTER 2027-01-17: remove per-request local history factory selection; register
    # account-scoped history.refresh capability with the same connector registry used for actions.
    def select_local_history(self, store, user_id, account_ref):
        if self.has_account(user_id, account_ref):
            return None
        account = next((a for a in store.accounts(user_id=user_id) if a['id'] == account_ref), None)
        if not account or not account['enabled'] or 'read' not in account['capabilities']:
            return None
        factory = self.local_history_factories.get(account['provider'])
        return factory(user_id, account_ref, account) if factory else None

    # REMOVE_AFTER 2027-01-17: delete LegacyHistoryConnector direct-provider compatibility route;
    # registered history.refresh must project exact account/peer/message IDs and preserve pagination.
    def select_legacy_history(self, store, user_id, account_ref, provider):
        if self.has_account(user_id, account_ref):
            return None
        account=next((a for a in store.accounts(user_id=user_id) if a['id']==account_ref),None)
        if (not account or not account['enabled'] or 'read' not in account['capabilities']
                or getattr(provider,'authorized_user',user_id)!=user_id
                or not callable(getattr(provider,'history',None))
                or not callable(getattr(provider,'import_projection',None))):
            return None
        from .legacy_history_connector import LegacyHistoryConnector
        return LegacyHistoryConnector(store,provider,user_id,account_ref)

    def select_local_media(self, store, user_id, account_ref, source, operation, *, presentation=False):
        if self.has_account(user_id, account_ref) and not presentation:
            return None
        account = next((a for a in store.accounts(user_id=user_id) if a['id'] == account_ref), None)
        provider = account['provider'] if account else source if not account_ref else None
        factory = self.local_media_factories.get(provider)
        binding = factory(user_id, account_ref) if factory else None
        return binding if binding is not None and operation in binding.capabilities() and (not presentation or getattr(binding, 'registered_metadata', False)) else None

    @classmethod
    def from_environment(cls, local_factories=None):
        read_evaluator = configured_read_evaluator()
        entries = json.loads(os.environ.get('USERIO_CONNECTORS_V1', '[]'))
        if not isinstance(entries, list):
            raise ValueError('invalid connector configuration')
        registrations = {}
        for entry in entries:
            if not isinstance(entry, dict):
                raise ValueError('invalid connector configuration')
            entry = dict(entry)
            policy = http_download_policy(entry.pop('http_download_max_bytes', DEFAULT_HTTP_BYTES), entry.pop('http_download_max_index', 99))
            if any(not isinstance(value, str) or not value for value in entry.values()):
                raise ValueError('invalid connector configuration')
            key = (entry['user_id'], entry['account_ref'])
            if set(entry) == {'user_id', 'account_ref', 'url', 'token_file'}:
                connector = HttpConnector(entry['url'], token_file=entry['token_file'])
            elif set(entry) == {'user_id', 'account_ref', 'adapter'} and entry['adapter'] in (local_factories or {}):
                connector = local_factories[entry['adapter']](*key)
            else:
                raise ValueError('invalid connector configuration')
            if policy != (DEFAULT_HTTP_BYTES, 99):
                connector.http_download_policy = policy
            registrations.setdefault(key, []).append(connector)
        return cls(registrations, read_evaluator=read_evaluator)

    def has_account(self, user_id, account_ref):
        return (user_id, account_ref) in self.registrations or bool(self.connectors(user_id, account_ref))

    def connectors(self, user_id, account_ref):
        key = (user_id, account_ref)
        if key in self.registrations:
            return self.registrations[key]
        found = self.linked(user_id, account_ref) if self.linked else None
        return () if found is None else (found,)

    def project_telegram_contact(self, account_ref, username, result):
        from .contact_projection import project_registered_telegram_contact
        from .rust_core_binding import CoreBindingError
        try:
            return project_registered_telegram_contact(self._read_evaluator, account_ref, username, result)
        except CoreBindingError:
            raise ConnectorError('unknown') from None

    def advertised(self, user_id, account_ref):
        from .connector_capabilities import project_capabilities
        if not self.has_account(user_id, account_ref):
            raise ConnectorError('unavailable')
        try:
            return [(connector, project_capabilities(self._read_evaluator, connector.capabilities()))
                    for connector in self.connectors(user_id, account_ref)]
        except ConnectorError as error:
            if str(error) == 'forbidden':
                raise
            raise ConnectorError('unavailable') from None
        except Exception:
            raise ConnectorError('unavailable') from None

    def select(self, user_id, account_ref, operation):
        return self.select_with_capabilities(user_id, account_ref, operation)[0]

    def select_with_capabilities(self, user_id, account_ref, operation):
        """One discovery for both: a linked account gets a new connector object on every lookup."""
        eligible = [found for found in self.advertised(user_id, account_ref) if operation in found[1]]
        if not eligible:
            raise ConnectorError('unsupported_operation')
        if len(eligible) != 1:
            raise ConnectorError('invalid_request')
        return eligible[0]

    def execute(self, user_id, account_ref, operation, target, request_id=None, *, connector=None, http_download_limit=None):
        connector = connector or self.select(user_id, account_ref, operation)
        request = {'version': 1, 'request_id': request_id or uuid.uuid4().hex, 'operation': operation,
                   'account_ref': account_ref, 'input': target}
        response = (connector.execute_http_download(request, http_download_limit)
                    if http_download_limit is not None and isinstance(connector, HttpConnector) else connector.execute(request))
        if not isinstance(response, dict) or type(response.get('version')) is not int or response['version'] != 1 or response.get('request_id') != request['request_id'] or type(response.get('ok')) is not bool:
            raise ConnectorError('unknown')
        if not response['ok']:
            error = response.get('error')
            code = error.get('code') if isinstance(error, dict) else None
            effect = error.get('effect') if isinstance(error, dict) else None
            if operation in ('channels.read', 'history', 'history.refresh'):
                raise ConnectorError(*_normalized_read_error(code, effect, evaluator=self._read_evaluator))
            allowed = {'unsupported_operation', 'invalid_request', 'forbidden', 'not_found'}
            if operation in ('forum_topics.list', 'forum_topics.create') and effect == 'none':
                # A stable connector refusal reason, shown to the caller; nothing was changed.
                reason, name = error.get('reason'), error.get('rpc_error')
                if code == 'provider_rejected' and isinstance(name, str) and re.fullmatch(r'[A-Z][A-Z0-9_]{0,127}', name):
                    raise ConnectorError(code, 'none', rpc_error=name)
                if isinstance(reason, str) and re.fullmatch(r'[a-z][a-z0-9_]{0,63}', reason):
                    raise ConnectorError(code if code in allowed | {'unavailable'} else 'unknown', 'none', reason=reason)
            if operation == 'group_create' and effect == 'none':
                if code == 'unavailable':
                    raise ConnectorError(code, 'none')
                if code == 'provider_rejected':
                    name = error.get('rpc_error')
                    raise ConnectorError(code, 'none', rpc_error=name if isinstance(name, str)
                                         and re.fullmatch(r'[A-Z][A-Z0-9_]{0,127}', name) else None)
            raise ConnectorError(code if code in allowed | {'unavailable', 'unknown'} else 'unknown',
                                 'none' if effect == 'none' and code in allowed else 'unknown')
        result = response.get('result')
        draft = operation in ('reply','schedule','media_send') and target.get('kind') == 'draft'
        if not isinstance(result, dict) or (operation not in {'channels.read', 'history', 'history.refresh', 'http.media.metadata', 'contact.resolve'} and not draft and response.get('effect') != 'accepted'):
            raise ConnectorError('unknown')
        if draft and (
            result.get('status') != ('scheduled' if operation=='schedule' else 'sent') or result.get('peer_ref') != target.get('peer_ref')
            or not isinstance(result.get('message_ref'), str) or not result['message_ref']
        ):
            raise ConnectorError('unknown')
        return result

    def read(self, user_id, account_ref, target):
        result = self.execute(user_id, account_ref, 'channels.read', target)
        if self._read_evaluator is not None:
            if not valid_read(self._read_evaluator, 'read.validate_one', {'target':target,'result':result}):
                raise ConnectorError('unknown')
            return result
        # REMOVE_AFTER 2027-02-21: retire only the duplicate Python read-result shape validator;
        # use installed, compiled read.validate_one via the one core binding after exact fixture,
        # authorized consumer, malformed/error and rollback parity. Keep selection/execute/auth.
        key = 'chat' if 'chat_id' in target else 'message'
        if set(result) != {key} or not isinstance(result[key], dict):
            raise ConnectorError('unknown')
        return result

    def history(self, user_id, account_ref, target):
        try:
            connector = self.select(user_id, account_ref, 'history')
        except ConnectorError as error:
            if str(error) == 'unsupported_operation' or (str(error) == 'unavailable'
                    and len(self.connectors(user_id, account_ref)) == 1):
                return None
            raise
        result = self.execute(user_id, account_ref, 'history', target, connector=connector)
        if self._read_evaluator is not None:
            if not valid_read(self._read_evaluator, 'history.validate_stored',
                              {'account_ref':account_ref,'target':target,'result':result}):
                raise ConnectorError('unknown')
            return result
        # REMOVE_AFTER 2027-02-21: retire only the duplicate Python stored-history result validator;
        # history.validate_stored must preserve exact account/conversation, cursor, bounds,
        # fresh/partial/read-ACK distinctions and errors after packaged cutover. Keep select/None policy.
        if (result.get('schema') != 'userio.messenger.v1' or result.get('account_ref') != account_ref
                or result.get('conversation_id') != target['conversation_id']
                or not isinstance(result.get('messages'), list) or len(result['messages']) > target['limit']
                or not all(isinstance(item, dict) for item in result['messages'])
                or not isinstance(result.get('next_cursor'), str) or len(result['next_cursor']) > 1024
                or result.get('mode') != 'stored' or result.get('fresh') is not False
                or type(result.get('partial')) is not bool or type(result.get('more_stored')) is not bool
                or 'provider_read_acknowledged' in result and result['provider_read_acknowledged'] is not False):
            raise ConnectorError('unknown')
        return result


class MessengerConnector:
    def __init__(self, registry, store, user_id, account_ref):
        self.registry, self.store, self.authorized_user, self.account_ref = registry, store, user_id, account_ref

    @property
    def operations(self):
        from .messenger import OPERATIONS
        advertised = [caps for _, caps in self.registry.advertised(self.authorized_user, self.account_ref)]
        return {name for name in (*OPERATIONS, 'history.refresh', 'media_send', 'schedule',
                                  'scheduled_list', 'scheduled_edit', 'scheduled_cancel', 'group_create')
                if sum(name in caps for caps in advertised) == 1}

    def execute(self, envelope):
        payload = dict(envelope)
        if 'upload_id' in envelope['payload']:
            from .messenger_uploads import MessengerUploads
            payload['upload_data_base64'] = base64.b64encode(MessengerUploads(self.store, self.authorized_user).data(envelope)).decode('ascii')
        try:
            return self.registry.execute(self.authorized_user, self.account_ref, envelope['action'],
                                         payload, request_id=envelope['request_id'])
        except ConnectorError as error:
            if error.effect == 'none':
                from .contracts import DeliveryNotSubmittedError
                raise DeliveryNotSubmittedError(str(error)) from error
            raise

    def resolve_username(self, username):
        """Existing username history uses the registered read-only identity RPC.

        The caller applies the existing account-wide identity/history scope.
        Unlike the legacy mixed /resolve route, this never supports phone input.
        """
        from .messenger_telegram_mirror import IdentityReadUnavailable
        if not isinstance(username, str) or not re.fullmatch(r'[A-Za-z][A-Za-z0-9_]{4,31}', username):
            raise ValueError('invalid_telegram_username')
        account = next((row for row in self.store.accounts(user_id=self.authorized_user)
                        if row['id'] == self.account_ref), None)
        if (not account or account['provider'] != 'telegram' or not account['enabled']
                or 'read' not in account['capabilities']
                or not self.store.capability_enabled('read', user_id=self.authorized_user)):
            raise PermissionError('contact_resolution_forbidden')
        try:
            result = self.registry.execute(self.authorized_user, self.account_ref,
                                           'contact.resolve', {'username': username})
        except ConnectorError as error:
            if str(error) == 'forbidden':
                raise PermissionError('contact_resolution_forbidden') from None
            # V1 generic errors do not prove a particular native RPC code or
            # retry interval; preserve UNKNOWN instead of inventing absence.
            raise IdentityReadUnavailable() from None
        try:
            projection = self.registry.project_telegram_contact(self.account_ref, username, result)
        except ConnectorError:
            raise IdentityReadUnavailable('INVALID_RESPONSE') from None
        # The native result need not repeat account_ref: the registry
        # selects exactly the configured user/account and verifies request id.
        return {'account_ref': self.account_ref, 'peer_id': projection['peer_id']}

    def media(self, projected, *, attachment_index=0):
        connector = self.registry.select(self.authorized_user, self.account_ref, 'download')
        max_bytes, max_index = http_download_policy(*getattr(connector, 'http_download_policy', (DEFAULT_HTTP_BYTES, 99)))
        if type(attachment_index) is not int or not 0 <= attachment_index <= max_index:
            raise ValueError('invalid_attachment_index')
        return self.registry.execute(self.authorized_user, self.account_ref, 'download',
                                     {'message': projected, 'attachment_index': attachment_index},
                                     connector=connector, http_download_limit=max_bytes)

    def prepare_button_click(self, *, conversation, message, row, column, button_text):
        """Preflight one exact Telegram callback through the shared connector."""
        if conversation.get('source') != 'telegram' or conversation.get('account_ref') != self.account_ref:
            raise ConnectorError('forbidden', effect='none')
        message_id = str(message.get('message_id') or '')
        peer_id = str(conversation.get('peer_id') or '')
        prefix = f'{self.account_ref}|{peer_id}:'
        legacy = f'{peer_id}:'
        provider_id = message_id[len(prefix):] if message_id.startswith(prefix) else message_id[len(legacy):] if message_id.startswith(legacy) else ''
        if not provider_id.isdigit() or int(provider_id) <= 0:
            raise ConnectorError('forbidden', effect='none')
        connector = self.registry.select(self.authorized_user, self.account_ref, 'button_click')
        prepare = getattr(connector, 'prepare_button_click', None)
        if not callable(prepare):
            raise ConnectorError('unsupported_operation')
        return prepare(account_ref=self.account_ref, peer_id=peer_id, message_id=provider_id,
                       row=row, column=column, button_text=button_text)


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
