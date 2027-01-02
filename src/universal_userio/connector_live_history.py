"""Validate a trusted connector's complete history page before passive import."""
import json
import math
import time

from .adapters import inbox_message_from_envelope
from .connector_contract import ConnectorError
from .poll_history_storage import aggregate_wire_shape, project_retained_poll
from .rust_core_binding import CoreBindingError, evaluate_result, store_read_evaluator, valid_read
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


def _selected_refresh_item_shape(evaluator, account_ref, conv, item):
    """Selected core validates the existing ordinary row's metadata shape only.

    The registry caller already owns account/conversation admission. Raw body,
    media, author value and poll stay out of this structural ABI. The existing
    canonical provider-ID/current stored conversation checks remain mandatory.
    """
    source, author = item['source'], item['author']
    scope = {'account_ref': account_ref, 'conversation_id': conv['id'],
             'peer_id': conv['peer_id'], 'channel': conv['source']}
    # Wrong-type claims become null, never copied as arbitrary provider JSON.
    coordinates = {key: source.get(key) if isinstance(source.get(key), str) else None
                   for key in (*scope, 'message_id', 'provider_message_id')}
    direction = source.get('direction')
    coordinates['direction'] = direction if isinstance(direction, str) and direction in {
        'incoming', 'outgoing', 'system'} else None
    at = item.get('at')
    try:
        valid_at = type(at) in (int, float) and math.isfinite(at)
    except OverflowError:
        valid_at = False
    return valid_read(evaluator, 'history.validate_refresh_item_shape', {
        'scope': scope, 'source': coordinates,
        'author_id_chars': len(author['id']) if isinstance(author.get('id'), str) else None,
        'text_chars': len(item['text']) if isinstance(item.get('text'), str) else None,
        'media_count': len(item['media']) if isinstance(item.get('media'), list) else None,
        'reply_to_is_string': isinstance(source.get('reply_to_provider_message_id', ''), str),
        'thread_id_is_string': isinstance(source.get('thread_id', ''), str),
        'at': at if valid_at else None,
    })


def _selected_refresh_header_shape(evaluator, limit, page, messages):
    # The connector registry already selected the trusted ordinary provider
    # path. Only fixed header shape metadata crosses the local pure ABI.
    next_cursor = page.get('next_cursor')
    return valid_read(evaluator, 'history.validate_refresh_header_shape', {
        'limit': limit,
        'message_count': len(messages) if isinstance(messages, list) else None,
        'cursor_chars': len(next_cursor) if isinstance(next_cursor, str) else None,
        'partial': page['partial'] if type(page['partial']) is bool else None,
        'more_stored': page['more_stored'] if type(page['more_stored']) is bool else None,
        'page_limit': page['page_limit'] if type(page['page_limit']) is int
            and 0 <= page['page_limit'] <= limit else None,
    })


def refresh_history(api, registry, account_ref, conv, limit, cursor, *, connector=None):
    evaluator = store_read_evaluator(api.store)
    try:
        page = registry.execute(api.user, account_ref, 'history.refresh',
            {'conversation_id': conv['id'], 'limit': limit, 'cursor': cursor}, **({'connector':connector} if connector is not None else {}))
        # Local receipt time of the successful history operation, not a provider
        # timestamp and not a value supplied by an individual message.
        observed_at = time.time() if conv['source'] == 'telegram' else None
    except ConnectorError as error:
        if str(error) == 'unsupported_operation':
            raise ValueError('provider_history_unavailable') from None
        raise
    messages = page.get('messages')
    relay = connector is not None and getattr(connector, 'relay_evidence', False) is True
    mirror = connector is not None and getattr(connector, 'mirror_evidence', False) is True
    mirror_fields = {'exhausted','projection_complete','coverage','native_boundary','observed_at','native_fetched','provider_read_acknowledged'}
    expected = {'messages', 'next_cursor', 'partial', 'more_stored', 'page_limit'} | ({'omitted_count'} if relay else mirror_fields if mirror else set())
    if set(page) != expected:
        raise ValueError('invalid_provider_history')
    selected_ordinary = evaluator is not None and conv['source'] == 'telegram' and not relay and not mirror
    if selected_ordinary:
        if not _selected_refresh_header_shape(evaluator, limit, page, messages):
            raise ValueError('invalid_provider_history')
    # REMOVE_AFTER 2027-03-31: retain the unselected and extended evidence
    # header path until their native parity and caller binding are proven.
    elif (not isinstance(messages, list) or len(messages) > limit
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
    if not unique_live_history_ids([_identity_pair(item) for item in messages],
                                   evaluator=evaluator):
        raise ValueError('invalid_provider_history')
    keep_polls = conv['source'] == 'telegram' and not (relay or mirror)
    prepared = []
    poll_observations = []
    projected_messages = []
    for item in messages:
        if not isinstance(item, dict) or not isinstance(item.get('source'), dict) or not isinstance(item.get('author'), dict):
            raise ValueError('invalid_provider_history')
        source, author = item['source'], item['author']
        mid, provider_id = source.get('message_id'), source.get('provider_message_id')
        # Keep the existing independent scope/identity fence before the
        # selected core or any same-owner message lookup. A malformed native
        # evaluator cannot turn a foreign page claim into account authority.
        if ((source.get('account_ref'), source.get('conversation_id'), source.get('peer_id'), source.get('channel'))
                != (account_ref, conv['id'], conv['peer_id'], conv['source'])
                or not isinstance(mid, str) or not mid or len(mid) > 512
                or not isinstance(provider_id, str) or not provider_id or len(provider_id) > 256):
            raise ValueError('invalid_provider_history')
        if selected_ordinary:
            if not _selected_refresh_item_shape(evaluator, account_ref, conv, item):
                raise ValueError('invalid_provider_history')
        # REMOVE_AFTER 2027-03-31: retain unselected and other-channel row
        # validation until their native parity and caller binding are proven.
        elif (not isinstance(author.get('id'), str) or not author['id'] or len(author['id']) > 512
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
        if selected_ordinary and 'poll' in item:
            # The existing admitted registry and canonical message projection
            # have checked these coordinates. Only the aggregate and the
            # relevant coordinates cross the pure local ABI. This neither
            # constructs persistence authority nor changes passive import.
            canonical = normalized['source']
            scope = {'user_id': api.user, 'account_ref': account_ref,
                     'conversation_id': conv['id'], 'peer_id': conv['peer_id'],
                     'channel': conv['source'], 'message_id': canonical['message_id'],
                     'provider_message_id': canonical['provider_message_id']}
            evidence = {'source': {k: source[k] for k in scope if k != 'user_id'},
                        'at': item['at'], 'poll': item['poll']}
            try:
                result = evaluate_result(evaluator, 'history.project_poll_observation',
                                         {'scope': scope, 'item': evidence, 'observed_at': observed_at})
                if (type(result) is not dict or set(result) != {'poll'}
                        or json.dumps(result['poll'], sort_keys=True, allow_nan=False)
                        != json.dumps(item['poll'], sort_keys=True, allow_nan=False)):
                    raise CoreBindingError()
            except (CoreBindingError, TypeError, ValueError):
                raise ValueError('invalid_provider_history') from None
            item = {**item, 'poll': result['poll']}
            poll_observations.append((mid,provider_id,item['at'],observed_at,result['poll']))
        elif keep_polls and 'poll' in item:
            # Explicit Python rollback only; do not retry an invalid native result.
            if not aggregate_wire_shape(item['poll']):
                raise ValueError('invalid_provider_history')
            poll_observations.append((mid,provider_id,item['at'],observed_at,item['poll']))
        projected_messages.append(item)
        prepared.append(connector.prepare_projection(item, conv) if relay else inbox_message_from_envelope({'schema':'universal.inbox.message.v1',
            'source':conv['source'], 'message_id':mid, 'sender':author['id'],
            'sender_name':author.get('name') or '', 'body':item['text'], 'received_at':item['at'],
            'direction':source.get('direction'), 'edited_at':item.get('edited_at', 0),
            'peer_id':conv['peer_id'], 'conversation_kind':conv['conversation_kind'],
            'provider_reply_to':source.get('reply_to_provider_message_id') or '',
            'provider_thread_id':source.get('thread_id') or '',
            'attachments':_passive_history_media(api,conv,item,existing),
            'reconciliation':True}, received_at=item['at']))
    page = {**page, 'messages': projected_messages}
    if not mirror:
        if keep_polls:
            retained = api.store.ingest_history_page(prepared, conversation=conv, user_id=api.user,
                account_ref=account_ref, poll_observations=poll_observations, poll_evaluator=evaluator)
            # Both modes share the same verified retained snapshot and local receipt.
            page = {**page, 'messages': [project_retained_poll(item, retained)
                                         for item in projected_messages]}
        else:
            api.store.ingest_history_page(prepared, conversation=conv, user_id=api.user, account_ref=account_ref)
    if relay or mirror:
        page = {key:value for key,value in page.items() if key not in {'more_stored','page_limit'}}
    return {'schema':'userio.messenger.v1', 'account_ref':account_ref, 'conversation_id':conv['id'],
            **page, 'fresh':True, 'mode':'provider', 'provider_read_acknowledged':False}
