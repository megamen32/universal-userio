"""Validate a trusted connector's complete history page before passive import."""
import math

from .adapters import inbox_message_from_envelope
from .connector_contract import ConnectorError


def refresh_history(api, registry, account_ref, conv, limit, cursor, *, connector=None):
    try:
        page = registry.execute(api.user, account_ref, 'history.refresh',
            {'conversation_id': conv['id'], 'limit': limit, 'cursor': cursor}, **({'connector':connector} if connector is not None else {}))
    except ConnectorError as error:
        if str(error) == 'unsupported_operation':
            raise ValueError('provider_history_unavailable') from None
        raise
    messages = page.get('messages')
    relay = connector is not None and getattr(connector, 'relay_evidence', False) is True
    expected = {'messages', 'next_cursor', 'partial', 'more_stored', 'page_limit'} | ({'omitted_count'} if relay else set())
    if (set(page) != expected
            or not isinstance(messages, list) or len(messages) > limit
            or not isinstance(page.get('next_cursor'), str) or len(page['next_cursor']) > 1024
            or type(page.get('partial')) is not bool or type(page.get('more_stored')) is not bool
            or type(page.get('page_limit')) is not int or not 1 <= page['page_limit'] <= limit
            or len(messages) > page['page_limit']
            or relay and (type(page['omitted_count']) is not int or not 0 <= page['omitted_count'] <= limit
                          or len(messages) + page['omitted_count'] > limit
                          or page['omitted_count'] > 0 and not page['partial'])):
        raise ValueError('invalid_provider_history')
    prepared = []
    seen = set()
    for item in messages:
        if not isinstance(item, dict) or not isinstance(item.get('source'), dict) or not isinstance(item.get('author'), dict):
            raise ValueError('invalid_provider_history')
        source, author = item['source'], item['author']
        mid, provider_id = source.get('message_id'), source.get('provider_message_id')
        if ((source.get('account_ref'), source.get('conversation_id'), source.get('peer_id'), source.get('channel'))
                != (account_ref, conv['id'], conv['peer_id'], conv['source'])
                or not isinstance(mid, str) or not mid or len(mid) > 512 or mid in seen
                or not isinstance(provider_id, str) or not provider_id or len(provider_id) > 256
                or not isinstance(author.get('id'), str) or not author['id'] or len(author['id']) > 512
                or not isinstance(item.get('text'), str) or len(item['text']) > 1000000
                or not isinstance(item.get('media'), list) or len(item['media']) > 100
                or not isinstance(source.get('direction'), str) or source['direction'] not in {'incoming','outgoing','system'}
                or not isinstance(source.get('reply_to_provider_message_id', ''), str)
                or not isinstance(source.get('thread_id', ''), str)
                or type(item.get('at')) not in (int, float) or not math.isfinite(item['at']) or item['at'] <= 0):
            raise ValueError('invalid_provider_history')
        existing = api.store.message(mid, source=conv['source'], user_id=api.user)
        if existing and existing['conversation_id'] != conv['id']:
            raise ValueError('invalid_provider_history')
        normalized = api._project(conv, {'message_id':mid, 'direction':source['direction'],
            'sender':author['id'], 'sender_name':author.get('name') or '', 'body':item['text'],
            'received_at':item['at'], 'edited_at':item.get('edited_at', 0), 'attachments':item['media'],
            'provider_thread_id':source.get('thread_id') or '',
            'provider_reply_to':source.get('reply_to_provider_message_id') or ''})
        if normalized['source']['provider_message_id'] != provider_id:
            raise ValueError('invalid_provider_history')
        seen.add(mid)
        prepared.append(connector.prepare_projection(item, conv) if relay else inbox_message_from_envelope({'schema':'universal.inbox.message.v1',
            'source':conv['source'], 'message_id':mid, 'sender':author['id'],
            'sender_name':author.get('name') or '', 'body':item['text'], 'received_at':item['at'],
            'direction':source.get('direction'), 'edited_at':item.get('edited_at', 0),
            'peer_id':conv['peer_id'], 'conversation_kind':conv['conversation_kind'],
            'provider_reply_to':source.get('reply_to_provider_message_id') or '',
            'attachments':item['media'], 'reconciliation':True}, received_at=item['at']))
    api.store.ingest_history_page(prepared, conversation=conv, user_id=api.user, account_ref=account_ref)
    if relay:
        page = {key:value for key,value in page.items() if key not in {'more_stored','page_limit'}}
    return {'schema':'userio.messenger.v1', 'account_ref':account_ref, 'conversation_id':conv['id'],
            **page, 'fresh':True, 'mode':'provider', 'provider_read_acknowledged':False}
