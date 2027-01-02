"""Validate a trusted connector's complete history page before passive import."""
import json
import math
from time import time

from .adapters import inbox_message_from_envelope
from .connector_contract import ConnectorError
from .poll_history_storage import project_retained_poll, validate_aggregate
from .rust_core_binding import store_read_evaluator, valid_read
from .source_projection import routing_for


def _passive_history_media(api, conv, item, existing):
    media = list(item['media'])
    source, author = item['source'], item['author']
    if conv['source'] != 'telegram' or source['direction'] != 'outgoing':
        return media
    previous = routing_for(api.store.attachments_for_message(
        source=conv['source'], message_id=source['message_id'], user_id=api.user)) if existing else {}
    native = routing_for(media)
    owner = conv['account_ref'].split(':', 1)[-1]
    if not previous and not native and author['id'] == owner:
        return media
    routing = {**previous, **native}
    if routing.get('author_id') != author['id']:
        routing = {key:value for key,value in routing.items() if not key.startswith('author_')}
    routing['author_id'] = author['id']
    if author.get('name'):
        routing['author_name'] = author['name']
    attachment = {'kind':'telegram_routing','provider_ref':json.dumps(routing, ensure_ascii=False)}
    # Keep one canonical routing row, never expose it as a new media file.
    result = []
    inserted = False
    for value in media:
        if isinstance(value, dict) and value.get('kind') == 'telegram_routing':
            if not inserted:
                result.append(attachment)
                inserted = True
        else:
            result.append(value)
    if not inserted:
        result.append(attachment)
    return result


def unique_live_history_ids(identities, *, evaluator=None):
    """One native source per page, even when persisted aliases differ."""
    if evaluator is not None:
        return valid_read(evaluator, 'history.validate_refresh_identities', {'identities': identities})
    # REMOVE_AFTER 2027-03-31: remove duplicate Python reference after compiled
    # live history identity parity; retain caller scope and passive transaction.
    if type(identities) is not list:
        return False
    local, native = set(), set()
    for pair in identities:
        if (type(pair) is not list or len(pair) != 2 or not isinstance(pair[0], str)
                or not 0 < len(pair[0]) <= 512 or not isinstance(pair[1], str)
                or not 0 < len(pair[1]) <= 256 or pair[0] in local or pair[1] in native):
            return False
        local.add(pair[0]); native.add(pair[1])
    return True


def _identity_pair(item):
    source = item.get('source') if isinstance(item, dict) else None
    return [source.get('message_id'), source.get('provider_message_id')] if isinstance(source, dict) else None


def refresh_history(api, registry, account_ref, conv, limit, cursor, *, connector=None):
    try:
        page = registry.execute(api.user, account_ref, 'history.refresh',
            {'conversation_id': conv['id'], 'limit': limit, 'cursor': cursor}, **({'connector':connector} if connector is not None else {}))
    except ConnectorError as error:
        if str(error) == 'unsupported_operation':
            raise ValueError('provider_history_unavailable') from None
        raise
    seen_at = time()
    messages = page.get('messages')
    relay = connector is not None and getattr(connector, 'relay_evidence', False) is True
    mirror = connector is not None and getattr(connector, 'mirror_evidence', False) is True
    mirror_fields = {'exhausted','projection_complete','coverage','native_boundary','observed_at','native_fetched','provider_read_acknowledged'}
    expected = {'messages', 'next_cursor', 'partial', 'more_stored', 'page_limit'} | ({'omitted_count'} if relay else mirror_fields if mirror else set())
    if (set(page) != expected
            or not isinstance(messages, list) or len(messages) > limit
            or not isinstance(page.get('next_cursor'), str) or len(page['next_cursor']) > 1024
            or type(page.get('partial')) is not bool or type(page.get('more_stored')) is not bool
            or type(page.get('page_limit')) is not int or not 1 <= page['page_limit'] <= limit
            or len(messages) > page['page_limit']
            or relay and (type(page['omitted_count']) is not int or not 0 <= page['omitted_count'] <= limit
                          or len(messages) + page['omitted_count'] > limit
                          or page['omitted_count'] > 0 and not page['partial'])
            or mirror and (type(page['exhausted']) is not bool or type(page['projection_complete']) is not bool
                or page['coverage'] not in {'accessible_provider_history','bounded_native_history_page'}
                or not isinstance(page['native_boundary'],dict) or type(page['observed_at']) not in (int,float)
                or not math.isfinite(page['observed_at']) or page['provider_read_acknowledged'] is not False
                or set(page['native_boundary']) != {'before_id','oldest_id','fetched','terminal_empty'}
                or type(page['native_boundary']['before_id']) is not int
                or type(page['native_boundary']['terminal_empty']) is not bool
                or (page['native_boundary']['oldest_id'] is not None and type(page['native_boundary']['oldest_id']) is not int)
                or (page['native_boundary']['fetched'] is not None and type(page['native_boundary']['fetched']) is not int)
                or (page['native_fetched'] is not None and type(page['native_fetched']) is not int)
                or page['native_fetched'] != page['native_boundary']['fetched']
                or page['exhausted'] != page['native_boundary']['terminal_empty']
                or page['exhausted'] and (not page['projection_complete'] or page['partial'])
                or page['exhausted'] != (page['coverage']=='accessible_provider_history'))):
        raise ValueError('invalid_provider_history')
    evaluator = store_read_evaluator(api.store)
    if not unique_live_history_ids([_identity_pair(item) for item in messages], evaluator=evaluator):
        raise ValueError('invalid_provider_history')
    keep_polls = conv['source'] == 'telegram' and not (relay or mirror)
    prepared = []
    observations = []
    for item in messages:
        if not isinstance(item, dict) or not isinstance(item.get('source'), dict) or not isinstance(item.get('author'), dict):
            raise ValueError('invalid_provider_history')
        source, author = item['source'], item['author']
        mid, provider_id = source.get('message_id'), source.get('provider_message_id')
        if ((source.get('account_ref'), source.get('conversation_id'), source.get('peer_id'), source.get('channel'))
                != (account_ref, conv['id'], conv['peer_id'], conv['source'])
                or not isinstance(mid, str) or not mid or len(mid) > 512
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
        if mirror and not existing:
            raise ValueError('invalid_provider_history')
        normalized = api._project(conv, {'message_id':mid, 'direction':source['direction'],
            'sender':author['id'], 'sender_name':author.get('name') or '', 'body':item['text'],
            'received_at':item['at'], 'edited_at':item.get('edited_at', 0), 'attachments':item['media'],
            'provider_thread_id':source.get('thread_id') or '',
            'provider_reply_to':source.get('reply_to_provider_message_id') or ''})
        if normalized['source']['provider_message_id'] != provider_id:
            raise ValueError('invalid_provider_history')
        if keep_polls and 'poll' in item:
            poll = validate_aggregate(item, api.user, conv, seen_at, evaluator)
            observations.append((mid, provider_id, item['at'], poll))
        prepared.append(connector.prepare_projection(item, conv) if relay else inbox_message_from_envelope({'schema':'universal.inbox.message.v1',
            'source':conv['source'], 'message_id':mid, 'sender':author['id'],
            'sender_name':author.get('name') or '', 'body':item['text'], 'received_at':item['at'],
            'direction':source.get('direction'), 'edited_at':item.get('edited_at', 0),
            'peer_id':conv['peer_id'], 'conversation_kind':conv['conversation_kind'],
            'provider_reply_to':source.get('reply_to_provider_message_id') or '',
            'provider_thread_id':source.get('thread_id') or '',
            'attachments':_passive_history_media(api,conv,item,existing),
            'reconciliation':True}, received_at=item['at']))
    if keep_polls:
        retained = api.store.ingest_history_page(
            prepared, conversation=conv, user_id=api.user, account_ref=account_ref,
            poll_observed_at=seen_at, poll_observations=observations,
        )
        page = {**page, 'messages': [project_retained_poll(item, retained) for item in messages]}
    elif not mirror:
        api.store.ingest_history_page(prepared, conversation=conv, user_id=api.user, account_ref=account_ref)
    if relay or mirror:
        page = {key:value for key,value in page.items() if key not in {'more_stored','page_limit'}}
    return {'schema':'userio.messenger.v1', 'account_ref':account_ref, 'conversation_id':conv['id'],
            **page, 'fresh':True, 'mode':'provider', 'provider_read_acknowledged':False}
