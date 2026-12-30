"""MCP binding for account-wide v1 connector capabilities."""
import hashlib

from . import connector_source, stored_account
from .rust_core_binding import store_read_evaluator

READ = ('account_events', 'reconcile', 'history_page', 'search_groups', 'profile', 'conversation', 'own_profile',
        'own_showcase')
WRITE = ('delete_own', 'join_group', 'forward', 'set_profile', 'set_showcase')
# These concern the account itself and name no chat with a person.
ACCOUNT_WIDE = ('account_events', 'search_groups', 'own_profile', 'set_profile', 'own_showcase', 'set_showcase')
FLAGS = (*READ, *WRITE, 'first_contact', 'group_reply', 'read_receipts', 'formatting', 'media_send')


def run(api, tool, account_ref, operation, *, conversation_id=None, confirm=False, **data):
    api._allow(account_ref, 'read')
    grants = api.principal.messenger_grants
    grant = next((g for g in grants or () if g['account_ref'] == account_ref), None)
    if grants is not None and (not grant or grant['chats'] is not None):
        raise PermissionError('account_scope_required')
    registry = getattr(api.service, 'connector_registry', None)
    routes = (registry.advertised(api.user, account_ref)
              if registry and registry.has_account(api.user, account_ref) else [])
    # A connector may offer only sending or files; the store still answers for its account.
    registered = any(not caps.isdisjoint((*READ, *WRITE)) for _, caps in routes)
    writable = (not api.principal.read_only and (not grant or grant['access'] == 'read_write')
                and 'reply' in api._account(account_ref)['capabilities']
                and api.store.capability_enabled('send', user_id=api.user)
                and api.store.send_enabled(user_id=api.user))
    if tool == 'account_write':
        if not writable or confirm is not True or operation not in WRITE:
            raise PermissionError('write_not_allowed')
    elif operation == 'flags':
        if not registered:
            can = stored_account.offered(api, account_ref)
            can['media_send'] = writable and sum('media_send' in caps for _, caps in routes) == 1
            return {'ok': True, 'flags': {name: can.get(name, False) for name in FLAGS}}
        flags = {name: sum(name in caps for _, caps in routes) == 1 and (name in READ or name == 'read_receipts' or writable)
                 for name in FLAGS}
        if grant and grant.get('linked'):
            # The core opens a chat by itself; for a person only seen so far it asks who that is.
            flags.update(set_profile=False, set_showcase=False, conversation=flags['profile'])
        return {'ok': True, 'flags': flags}
    elif operation not in READ:
        raise ValueError('unsupported_operation')
    if conversation_id:
        chat = api._conversation(account_ref, conversation_id)
        if 'peer_ref' in data and data['peer_ref'] != str(chat['peer_id']):
            raise ValueError('chat_mismatch')
        data['peer_ref'] = str(chat['peer_id'])
    if operation not in ACCOUNT_WIDE and not data.get('peer_ref'):
        raise ValueError('peer_required')
    if operation in WRITE or operation == 'reconcile':
        key = data.get('request_id')
        if not isinstance(key, str) or not 16 <= len(key) <= 80 or not key.isascii() or not key.replace('_','a').replace('-','a').isalnum():
            raise ValueError('request_id_required')
        if operation in ('reconcile', 'forward'):
            data['request_id'] = 'draft_web_' + hashlib.sha256(f'{api.user}:{key}'.encode()).hexdigest()
    if 'entities' in data:
        # Styles reach only a connector, and only when they fit the text.
        from . import draft_formatting
        spans = draft_formatting.normalize(str(data.get('text') or ''), data.pop('entities'),
                                           evaluator=store_read_evaluator(api.store))
        if spans and registered and operation == 'forward':
            data['entities'] = spans
    if registered and operation != 'conversation':
        identifier = data.pop('identifier', None)
        if operation == 'profile' and identifier:
            stored_account.remember(api, account_ref, data['peer_ref'], identifier)
        result = registry.execute(api.user, account_ref, operation, data)
    else:
        try:
            result = stored_account.execute(api, account_ref, operation, data)
        except KeyError:
            if not registered or operation != 'conversation' or not any('profile' in caps for _, caps in routes):
                raise
            result = connector_source.open_person(api, registry, account_ref, data['peer_ref'])
    return {'ok': True, 'result': result}
