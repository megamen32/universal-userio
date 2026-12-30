"""List and create topics of one stored Telegram forum supergroup.

The registered account connector reads the channel itself before each call:
it must be a joined forum, and creation needs creator or manage_topics admin
rights. This module checks the UserIO credential first and never retries a
creation under a new identity. Update, close, delete and pin are not offered.
"""
from __future__ import annotations

import hashlib
import re

from .connector_contract import ConnectorError

ACCOUNT = re.compile(r'telegram:[1-9][0-9]*')
FORUM_PEER = re.compile(r'-1[0-9]{12,18}')  # Bot API supergroup/channel id: -(10**12 + channel id)
REQUEST_ID = re.compile(r'[A-Za-z0-9:_-]{16,128}')
OFFSET_KEYS = ('offset_date', 'offset_id', 'offset_topic')
REASON = re.compile(r'[a-z][a-z0-9_]{0,63}')

MESSAGES = {
    'forum_manage_topics_required':
        'The Telegram account cannot create topics here: it needs to be the creator '
        'or an admin with the "manage topics" right in this forum.',
    'forum_supergroup_required': 'This chat is not a Telegram forum supergroup with topics enabled.',
    'forum_membership_required': 'The Telegram account is not a member of this forum.',
    'forum_supergroup_conversation_required': 'Topics exist only in Telegram supergroups; this chat is not one.',
    'telegram_admin_permission_required':
        'This credential has no Telegram admin permission for the account, so it cannot create topics.',
    'read_only_token': 'This credential is read-only.',
    'idempotency_conflict': 'This request_id was already used for a different topic. Use a new request_id.',
    'invalid_topic_title': 'The title must be non-empty, at most 128 UTF-8 bytes, without control characters.',
    'invalid_topic_limit': 'limit must be an integer from 1 to 100.',
    'invalid_topic_offset': 'offset accepts only offset_date, offset_id and offset_topic from a previous next_offset.',
    'invalid_request_id': 'request_id must be 16-128 characters: letters, digits, ":", "_" or "-".',
    'forum_topics_provider_not_supported': 'This account has no connector that can read or create forum topics.',
}


class Refused(Exception):
    def __init__(self, reason):
        super().__init__(reason)
        self.reason = reason


def valid_title(title):
    return (isinstance(title, str) and bool(title.strip()) and len(title.encode('utf-8')) <= 128
            and not any(ord(c) < 32 or ord(c) == 127 for c in title))


def valid_offset(offset):
    return (isinstance(offset, dict) and not set(offset) - set(OFFSET_KEYS)
            and all(type(v) is int and 0 <= v <= 2147483647 for v in offset.values()))


def action_id(user, account_ref, request_id):
    """Stable connector journal key: one request_id is one creation for this user and account."""
    seed = '\n'.join((user, account_ref, 'forum_topic_create', request_id)).encode()
    return 'action_' + hashlib.sha256(seed).hexdigest()


def _registry(api, account_ref):
    registry = getattr(api.service, 'connector_registry', None)
    if registry is None or not registry.has_account(api.user, account_ref):
        raise Refused('forum_topics_provider_not_supported')
    return registry


def _forum(api, account_ref, conversation_id):
    if not isinstance(account_ref, str) or not ACCOUNT.fullmatch(account_ref):
        raise ValueError('stable_telegram_account_ref_required')
    if not isinstance(conversation_id, str) or not conversation_id:
        raise ValueError('conversation_id_required')
    registry = _registry(api, account_ref)
    api._allow(account_ref, 'read')
    conversation = api._conversation(account_ref, conversation_id)
    peer = str(conversation.get('peer_id') or '')
    if conversation.get('source') != 'telegram' or not FORUM_PEER.fullmatch(peer) or int(peer) >= -10**12:
        raise Refused('forum_supergroup_conversation_required')
    return registry


def _call(api, registry, account_ref, operation, target, request_id=None):
    try:
        return registry.execute(api.user, account_ref, operation, target, request_id)
    except ConnectorError as error:
        if error.effect == 'none' and error.reason:
            raise Refused(error.reason) from error
        if error.effect == 'none' and error.rpc_error:
            return {'refused_by_telegram': error.rpc_error}
        if error.effect == 'none':
            raise ValueError(str(error)) from error
        raise


def list_topics(api, account_ref, conversation_id, limit=100, offset=None):
    registry = _forum(api, account_ref, conversation_id)
    if type(limit) is not int or not 1 <= limit <= 100:
        raise Refused('invalid_topic_limit')
    offset = {} if offset is None else offset
    if not valid_offset(offset):
        raise Refused('invalid_topic_offset')
    try:
        result = _call(api, registry, account_ref, 'forum_topics.list',
                       {'conversation_id': conversation_id, 'limit': limit, 'offset': offset})
    except ConnectorError as error:
        raise ValueError('forum_topics_provider_unavailable') from error
    if (result.get('account_id') != account_ref or result.get('conversation_id') != conversation_id
            or result.get('forum') is not True or not isinstance(result.get('topics'), list)
            or not (result.get('next_offset') is None or valid_offset(result['next_offset']))):
        raise ValueError('forum_topics_identity_conflict')
    return {'ok': True, 'account_ref': account_ref, 'conversation_id': conversation_id,
            **{key: result.get(key) for key in ('forum', 'can_create_topic', 'topics', 'total_count', 'next_offset')}}


def _allow_create(api, account_ref):
    principal = api.principal
    if principal.read_only:
        raise Refused('read_only_token')
    if principal.messenger_grants is not None:
        grant = next((g for g in principal.messenger_grants if g['account_ref'] == account_ref), None)
        if grant is None or not grant.get('telegram_admin', False) or grant['access'] != 'read_write':
            raise Refused('telegram_admin_permission_required')
    elif principal.messenger_accounts is not None:
        raise Refused('telegram_admin_permission_required')
    account = api._account(account_ref)
    if not account['enabled'] or 'reply' not in account['capabilities']:
        raise PermissionError('account_capability_disabled')
    if not api.store.capability_enabled('send', user_id=api.user):
        raise PermissionError('user_capability_disabled')


def create_topic(api, account_ref, conversation_id, title, request_id):
    _allow_create(api, account_ref)
    registry = _forum(api, account_ref, conversation_id)
    if not valid_title(title):
        raise Refused('invalid_topic_title')
    if not isinstance(request_id, str) or not REQUEST_ID.fullmatch(request_id):
        raise Refused('invalid_request_id')
    action = action_id(api.user, account_ref, request_id)
    unknown = {'ok': True, 'status': 'unknown', 'verified': False, 'request_id': request_id,
               'message': 'Telegram may have created the topic. Repeat the same call with the same '
                          'request_id to read the result; never retry with a new request_id.'}
    try:
        result = _call(api, registry, account_ref, 'forum_topics.create',
                       {'conversation_id': conversation_id, 'title': title}, action)
    except ConnectorError:
        return unknown
    if 'refused_by_telegram' in result:
        return {'ok': False, 'error': 'provider_rejected', 'rpc_error': result['refused_by_telegram'],
                'message': 'Telegram refused to create the topic; nothing was created.'}
    if (result.get('account_id') != account_ref or result.get('operation') != 'forum_topic_create'
            or result.get('conversation_id') != conversation_id or result.get('title') != title
            or result.get('receipt') != f'telegram-admin:{action}'):
        return unknown
    topic = result.get('topic')
    if (result.get('status') != 'complete' or result.get('verified') is not True or not isinstance(topic, dict)
            or not re.fullmatch(r'[1-9][0-9]*', str(topic.get('topic_id')))
            or topic.get('thread_id') != topic.get('topic_id') or topic.get('title') != title):
        return unknown
    return {'ok': True, 'status': 'complete', 'verified': True, 'request_id': request_id,
            'account_ref': account_ref, 'conversation_id': conversation_id, 'topic': topic}


def dispatch(api, op, arguments):
    try:
        if op == 'forum_topics.list':
            return list_topics(api, **arguments)
        if op == 'forum_topics.create':
            return create_topic(api, **arguments)
        raise KeyError('unknown_messenger_operation')
    except Refused as refusal:
        reason = refusal.reason if REASON.fullmatch(refusal.reason) else 'refused'
        return {'ok': False, 'error': reason, 'message': MESSAGES.get(reason, 'The request was refused; nothing was changed.')}
