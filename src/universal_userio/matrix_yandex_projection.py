"""Adapter-facing conversion for already selected ordinary Matrix/Yandex data.

The injected evaluator uses the existing local pure command envelope. This
module never obtains an account, grants a capability, reads a provider,
dispatches a message, opens a store or advances a cursor.
"""
import json
import math
import re

from .rust_core_binding import CoreBindingError, evaluate_result


def _optional_text(value):
    if not value:
        return None
    if type(value) is not str:
        # The typed provider DTO accepts ordinary string IDs, not arbitrary
        # JSON objects or identities coerced from another scalar type.
        raise CoreBindingError()
    return value


def _finite(value):
    try:
        return type(value) in (int, float) and math.isfinite(value)
    except OverflowError:
        return False


def _matrix_decoded(event):
    event_id = _optional_text(event.get('event_id'))
    sender = _optional_text(event.get('sender'))
    row = dict(event_id=event_id, sender=sender, timestamp_ms=None,
               timestamp_invalid=False, kind='other_event', body=None, original=None)
    if event.get('type') != 'm.room.message':
        return row
    try:
        stamp = float(event.get('origin_server_ts') or 0)
    except (TypeError, ValueError, OverflowError):
        stamp = None
    if _finite(stamp):
        row['timestamp_ms'] = stamp
    else:
        row['timestamp_invalid'] = True
    content = event.get('content') or {}
    relates = content.get('m.relates_to') or {} if isinstance(content, dict) else None
    # Carry deferred malformed content to the native evaluation; an irrelevant
    # duplicate or excluded own message must not fail the whole poll.
    if not isinstance(content, dict) or not isinstance(relates, dict):
        row['kind'] = 'invalid_message'
    elif relates.get('rel_type') == 'm.replace':
        new_content = content.get('m.new_content') or {}
        if not isinstance(new_content, dict):
            row['kind'] = 'invalid_message'
        else:
            body, original = new_content.get('body'), relates.get('event_id')
            row.update(kind='replacement', body=body if isinstance(body, str) else None,
                       original=original if isinstance(original, str) else None)
    elif content.get('msgtype') == 'm.text':
        body = content.get('body')
        row.update(kind='text', body=body if isinstance(body, str) else None)
    else:
        row['kind'] = 'other_message'
    return row


def matrix_accept_gap_page(evaluate, *, limit, received_count, chunk_count, end, stop):
    # The existing MatrixReader owns the exact decoded page and provider
    # continuation token. Only count and terminal-kind evidence passes the
    # pure local ABI. Neither room, cursor nor raw events are sent.
    end_kind = 'stop' if end == stop else 'missing' if not end else 'next'
    result = evaluate_result(evaluate, 'matrix.accept_gap_page', {
        'limit':limit, 'received_count':received_count, 'chunk_count':chunk_count,
        'end_kind':end_kind})
    if result == {'error':'history_batch_limit'}:
        raise RuntimeError('Matrix history batch exceeds limit')
    # A bad local answer cannot skip an unresolved provider gap, admit a
    # foreign termination, exceed the raw allowance or advance a cursor.
    if (type(result) is not dict or set(result) != {'complete'}
            or type(result['complete']) is not bool
            or result['complete'] != (end_kind != 'next')
            or received_count + chunk_count > limit):
        raise CoreBindingError()
    return result['complete']


def matrix_project_room(evaluate, *, room_id, events, own_sender, include_own, limit):
    decoded = [_matrix_decoded(event) for event in events if isinstance(event, dict)]
    result = evaluate_result(evaluate, 'matrix.project_room', {
        'room_id':room_id,'events':decoded,'own_sender':own_sender,
        'include_own':include_own,'limit':limit})
    if result == {'error':'batch_limit'}:
        raise RuntimeError('Matrix batch exceeds limit')
    if result == {'error':'invalid_timestamp'}:
        raise ValueError('invalid Matrix timestamp')
    if result == {'error':'invalid_content'}:
        raise ValueError('invalid Matrix content')
    if (type(result) is not dict or set(result) - {'duplicate_events'} != {'messages','consumed'}
            or type(result['messages']) is not list or type(result['consumed']) is not int
            or not len(result['messages']) <= result['consumed'] <= limit):
        raise CoreBindingError()
    # Validate complete ordered input identity and the batch count before
    # allowing the existing reader to advance its cursor. This is a result
    # check, not a fallback projection or provider/room selection.
    expected = []
    consumed = 0
    duplicates = 0
    seen = set()
    for item in decoded:
        event_id = item['event_id']
        if event_id and event_id in seen:
            duplicates += 1
            continue
        if event_id:
            seen.add(event_id)
        if item['kind']=='other_event' or (not include_own and item['sender']==own_sender):
            continue
        if item['timestamp_invalid'] or item['kind']=='invalid_message':
            raise CoreBindingError()  # a successful result is impossible
        if item['kind']=='text' and item['body'] is not None:
            projected_id = event_id
        elif item['kind']=='replacement' and item['original'] and item['body']:
            projected_id = item['original']
        else:
            continue
        consumed += 1
        if projected_id and item['sender']:
            expected.append((projected_id,item['sender'],item['body']))
    if result['consumed'] != consumed or len(result['messages']) != len(expected):
        raise CoreBindingError()
    for row, identity in zip(result['messages'], expected):
        if (type(row) is not dict
                or set(row) != {'room_id','event_id','sender','body','received_at','direction'}
                or row['room_id'] != room_id
                or not all(type(row[key]) is str for key in ('room_id','event_id','sender','body','direction'))
                or not row['event_id'] or not row['sender']
                or (row['event_id'],row['sender'],row['body']) != identity
                or row['direction'] != ('outgoing' if row['sender']==own_sender else 'incoming')
                or (not include_own and row['sender']==own_sender) or not _finite(row['received_at'])):
            raise CoreBindingError()
    # Older local evaluators omit the diagnostic; the same validation pass
    # already counted the skipped IDs without changing the projection.
    if 'duplicate_events' in result and (
            type(result['duplicate_events']) is not int or result['duplicate_events'] != duplicates):
        raise CoreBindingError()
    return result['messages'], result['consumed'], duplicates


def _yandex_decoded(item):
    server = item.get('ServerMessage', {})
    info = server.get('ServerMessageInfo', {})
    author = info.get('From', {})
    guid = str(author.get('Guid') or '')
    stamp = info.get('Timestamp')
    decoded = dict(timestamp=stamp if type(stamp) is int else None, last_edit_timestamp=None,
                   author_guid=guid or None, author_display=None,
                   author_is_robot=bool(author.get('IsRobot')), text_kind='absent', body=None,
                   attachments={'image':None,'misc_file':None,'voice':None})
    if not guid or type(stamp) is not int or stamp <= 0:
        return decoded
    plain = server.get('ClientMessage', {}).get('Plain', {})
    text = plain.get('Text') or ''
    body = str(text.get('MessageText') or '') if isinstance(text, dict) else str(text)
    decoded.update(text_kind='nested' if isinstance(text, dict) else 'direct', body=body,
                   author_display=str(author.get('DisplayName') or guid))
    for provider, slot in [('Image','image'),('MiscFile','misc_file'),('Voice','voice')]:
        if provider in plain:
            decoded['attachments'][slot] = json.dumps(plain[provider].get('FileInfo', {}))
    if body or any(value is not None for value in decoded['attachments'].values()):
        stamp = float(info.get('LastEditTimestamp') or 0)
        if not _finite(stamp):
            raise CoreBindingError()
        decoded['last_edit_timestamp'] = stamp
    return decoded


def yandex_project_chat(evaluate, *, chat, account_ref, own_guid, reconciliation):
    peer = chat['ChatId']
    partner = chat.get('PartnerInfo', {})
    group = chat.get('ChatInfo', {})
    private = bool(partner) or bool(re.fullmatch(r'[a-z0-9-]{36}_[a-z0-9-]{36}',peer))
    # Preserve the old selected-map error; an unused metadata map does not
    # participate in the ordinary projection.
    if not isinstance(partner if private else group, dict):
        raise CoreBindingError()
    decoded = [_yandex_decoded(item) for item in chat.get('Messages', [])]
    result = evaluate_result(evaluate, 'yandex.project_chat', {
        'peer':peer,'partner_present':bool(partner),
        'partner_display':str(partner.get('DisplayName') or '') if isinstance(partner,dict) else None,
        'chat_name':str(group.get('Name') or '') if isinstance(group,dict) else None,
        'messages':decoded,'account_ref':account_ref,'own_guid':own_guid,'reconciliation':reconciliation})
    if type(result) is not dict or set(result) != {'messages'} or type(result['messages']) is not list:
        raise CoreBindingError()
    # A membership set alone accepts omitted, repeated, or reordered rows.
    # Preserve the decoder's eligible input multiplicity and order so the
    # caller cannot mark a successful poll after an incomplete projection.
    expected = []
    for item in decoded:
        if item['timestamp'] is None or item['timestamp']<=0 or not item['author_guid']:
            continue
        attachments = tuple((kind,item['attachments'][slot]) for slot,kind in (
            ('image','image'),('misc_file','file'),('voice','voice')) if item['attachments'][slot] is not None)
        if item['body'] or attachments:
            expected.append((f"{account_ref}|{peer}:{item['timestamp']}",item['author_guid'],
                             item['body'] or '',attachments))
    if len(result['messages']) != len(expected):
        raise CoreBindingError()
    fields = {'source','message_id','sender','sender_name','body','attachments','received_at','edited_at',
              'direction','peer_id','conversation_title','conversation_kind','sender_is_bot','reconciliation'}
    for row, identity in zip(result['messages'], expected):
        if (type(row) is not dict or set(row) != fields
                or not all(type(row[key]) is str for key in fields - {
                    'attachments','received_at','edited_at','sender_is_bot','reconciliation'})
                or row['source'] != 'yandex' or row['peer_id'] != peer
                or row['direction'] != ('outgoing' if row['sender']==own_guid else 'incoming')
                or row['conversation_kind'] not in ('direct','channel','group')
                or type(row['sender_is_bot']) is not bool or row['reconciliation'] is not reconciliation
                or not _finite(row['received_at']) or not _finite(row['edited_at'])
                or type(row['attachments']) is not list):
            raise CoreBindingError()
        for index, attachment in enumerate(row['attachments']):
            if (type(attachment) is not dict or set(attachment) != {'kind','provider_ref','idx'}
                    or attachment['kind'] not in ('image','file','voice') or type(attachment['provider_ref']) is not str
                    or type(attachment['idx']) is not int or attachment['idx'] != index):
                raise CoreBindingError()
        if (row['message_id'],row['sender'],row['body'],
                tuple((a['kind'],a['provider_ref']) for a in row['attachments'])) != identity:
            raise CoreBindingError()
    return result['messages']
