"""Bring one exact provider message of a connector account into the store.

An account may answer in a chat that never wrote to it, such as a group it has
just joined. The draft needs that chat and the answered message to be stored.
Nothing is sent and nothing is acknowledged as read.
"""
import re
import time

from .inbound_connector import ingest
from .rust_core_binding import store_read_evaluator, valid_read


def resolve_source(api, registry, account_ref, peer_id, provider_message_id):
    page = registry.execute(api.user, account_ref, 'history_page', {
        'peer_ref': peer_id, 'cursor': str(int(provider_message_id) + 1), 'limit': 1})
    messages = page.get('messages')
    row = messages[0] if isinstance(messages, list) and messages else None
    # The page starts below the cursor, so a deleted message yields an older one.
    if not isinstance(row, dict) or row.get('message_ref') != provider_message_id or row.get('service'):
        raise ValueError('provider_source_not_found')
    if row.get('peer_ref') != peer_id or type(row.get('outgoing')) is not bool:
        raise ValueError('provider_source_mismatch')
    if not isinstance(row.get('text'), str) or not row['text'].strip():
        raise ValueError('provider_source_has_no_text')
    event = {'event_type': 'new_message', 'cursor': '0', 'message': {
        'id': int(provider_message_id), 'peer_id': int(peer_id), 'message': row['text'],
        'date': row['date'], 'outgoing': row['outgoing'], 'sender_id': row.get('sender'),
        'reply_to_msg_id': row.get('reply_to')}}
    if row['outgoing']:
        event['origin'] = 'unattributed'
    stored = ingest(api.service, {'user_id': api.user, 'account_ref': account_ref},
                    {'route_id': 'telegram', 'account_id': account_ref, 'event': event}, time.time())
    conversation = api._conversation(account_ref, stored['conversation_id'])
    message = api._project(conversation, api._message(conversation, stored['message_id']))
    return {'account_ref': account_ref, 'conversation_id': stored['conversation_id'],
            'message': message, 'fresh': True, 'provider_read_acknowledged': False}


def open_person(api, registry, account_ref, peer_ref):
    """The chat with a person the account has only seen, for example in a group.

    Such a person may have no username, so the provider confirms who the id is.
    Nothing is sent; the store only learns the chat that a first message needs.
    """
    if not re.fullmatch(r'[1-9][0-9]{0,18}', peer_ref):
        raise KeyError('conversation_not_found')
    found = registry.execute(api.user, account_ref, 'profile', {'peer_ref': peer_ref}).get('profile') or {}
    evaluator = store_read_evaluator(api.store)
    if evaluator is not None:
        if not isinstance(found, dict):
            raise KeyError('conversation_not_found')
        # This is the existing admitted profile receipt from the registry.
        # Only the fixed user-kind and bounded id shapes cross the pure
        # validation ABI, never the display name or arbitrary profile fields.
        profile_id = found.get('id')
        observed_id = (profile_id if (
            type(profile_id) is int and 0 <= profile_id < 10**19 or
            isinstance(profile_id, str) and len(profile_id) <= 19
            and profile_id.isascii() and profile_id.isdecimal()) else None)
        if not valid_read(evaluator, 'connector.validate_person_profile', {
            'peer_ref': peer_ref, 'profile_kind': 'user' if found.get('kind') == 'user' else None,
            'profile_id': observed_id}):
            raise KeyError('conversation_not_found')
        # An erroneous positive local validator cannot substitute a foreign
        # provider id for this account's exact requested person.
        if str(found.get('id')) != peer_ref:
            raise KeyError('conversation_not_found')
    # REMOVE_AFTER 2027-03-31: retain the Python rollback reference until
    # native profile parity and the compiled selected caller are accepted.
    elif found.get('kind') != 'user' or str(found.get('id')) != peer_ref:
        raise KeyError('conversation_not_found')
    name = found.get('name') or found.get('username') or peer_ref
    source = api._account(account_ref)['provider']
    chat = api.store.ensure_contact_conversation(
        source, str(name), user_id=api.user, account_ref=account_ref, peer_id=peer_ref, route_id=source)
    return {'conversation_id': str(chat['id']), 'peer_ref': peer_ref}
