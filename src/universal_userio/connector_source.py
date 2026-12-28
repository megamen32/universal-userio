"""Bring one exact provider message of a connector account into the store.

An account may answer in a chat that never wrote to it, such as a group it has
just joined. The draft needs that chat and the answered message to be stored.
Nothing is sent and nothing is acknowledged as read.
"""
import time

from .inbound_connector import ingest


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
