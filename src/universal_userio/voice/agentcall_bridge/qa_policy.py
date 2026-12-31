"""Explicit QA scope and authorization checks."""

from __future__ import annotations

import json
import os
import time



QA_TEST_SCOPE_ENV = 'AGENTCALL_QA_SCOPE'
QA_TEST_SYSTEM_PROMPT = (
    "Ты голосовой помощник в изолированном тестовом прогоне двух выданных владельцем "
    "ботов. Ты не имеешь доступа к личным данным, истории владельца, инструментам "
    "инцидентов, сессиям и телефону. Отвечай по существу на текущий вопрос, коротко "
    "и по-русски, без Markdown. Называй точные домены, адреса и коды, если это часть "
    "ответа. Не выдавай себя за владельца и не обещай действий, которых не было."
)


def _qa_owner_identity_ids():
    """Owner identity ids from the live identities map (empty when unavailable)."""
    path = (os.environ.get('EXMANAGER_VOICE_IDENTITIES_FILE')
            or '/etc/agentcall-secretary-identities.json')
    try:
        if not path or not os.path.isfile(path):
            return set()
        with open(path, 'r', encoding='utf-8') as stream:
            document = json.load(stream)
    except (OSError, ValueError):
        return set()
    if not isinstance(document, dict):
        return set()
    return {value for key, value in document.items()
            if isinstance(key, str) and key.startswith('phone:') and isinstance(value, str)}


def _qa_scope_pair(scope, room, transport, skip=None):
    """Participants the scope declares for one room+transport.

    The entry at ``skip`` is left out, so the pair is read from the scope
    independently of the entry that admits the call.
    """
    entries = scope.get('entries') if isinstance(scope, dict) else None
    participants = set()
    for position, entry in enumerate(entries or []):
        if skip is not None and position == skip:
            continue
        if not isinstance(entry, dict):
            continue
        if entry.get('room') != room or entry.get('transport') != transport:
            continue
        declared = entry.get('participants')
        if not isinstance(declared, list):
            continue
        participants.update(item for item in declared if isinstance(item, str) and item)
    return participants


def qa_test_admission(call_mode, prepared, now=None):
    """Allow a scoped test session only for an explicit, short-lived binding.

    The binding is caller+room+transport plus an expiry, held in the server-side
    environment (never in caller-supplied context). The matched entry must also
    name the scoped test pair, so a single caller alone never opens a session.
    Any mismatch denies.
    """
    if call_mode != 'qa_incoming' or prepared is None:
        return {'allowed': False, 'reason': 'not_qa_mode'}
    agent_context = prepared.agent_context or {}
    caller = agent_context.get('qa_caller')
    room = agent_context.get('qa_room')
    transport = agent_context.get('voice_transport')
    if not caller or not room or not transport:
        return {'allowed': False, 'reason': 'qa_binding_incomplete'}
    raw = os.environ.get(QA_TEST_SCOPE_ENV) or ''
    try:
        scope = json.loads(raw) if raw else {}
    except (TypeError, ValueError):
        return {'allowed': False, 'reason': 'qa_scope_unreadable'}
    entries = scope.get('entries') if isinstance(scope, dict) else None
    if not isinstance(entries, list):
        return {'allowed': False, 'reason': 'qa_scope_missing'}
    owner_ids = _qa_owner_identity_ids()
    mapped = scope.get('identity_map') if isinstance(scope, dict) else None
    if not isinstance(mapped, dict):
        mapped = {}
    resolved = mapped.get(caller)
    if isinstance(resolved, str) and resolved in owner_ids:
        return {'allowed': False, 'reason': 'qa_scope_is_owner_identity'}
    moment = time.time() if now is None else float(now)
    for position, entry in enumerate(entries):
        if not isinstance(entry, dict):
            continue
        if (entry.get('caller') != caller or entry.get('room') != room
                or entry.get('transport') != transport):
            continue
        expires = entry.get('expires_at')
        if not isinstance(expires, (int, float)) or float(expires) <= moment:
            return {'allowed': False, 'reason': 'qa_scope_expired'}
        # The pair binds the session to the scoped test participants: the scope
        # must declare the pair for this room+transport, and the entry that
        # admits this call must name the very same pair itself.
        pair = _qa_scope_pair(scope, room, transport, skip=position)
        declared = entry.get('participants')
        declared_set = ({item for item in declared if isinstance(item, str)}
                         if isinstance(declared, list) else set())
        if (caller not in pair or not declared_set or not pair <= declared_set):
            return {'allowed': False, 'reason': 'qa_scope_pair_incomplete'}
        return {'allowed': True, 'reason': 'qa_scope_admitted',
                'caller': caller, 'room': room, 'transport': transport}
    return {'allowed': False, 'reason': 'qa_scope_no_match'}



def qa_guest_promotion(prepared):
    """Allow an explicitly scoped, short-lived test pair to leave the guest branch.

    The binding is server-side (AGENTCALL_QA_SCOPE) and names the room, the
    transport, the participants and an expiry. Anything that does not match
    stays on the ordinary guest branch.
    """
    if prepared is None:
        return {'allowed': False, 'reason': 'not_prepared'}
    agent_context = prepared.agent_context or {}
    room = prepared.peer_ref
    transport = agent_context.get('voice_transport')
    raw = os.environ.get(QA_TEST_SCOPE_ENV) or ''
    try:
        scope = json.loads(raw) if raw else {}
    except (TypeError, ValueError):
        return {'allowed': False, 'reason': 'qa_scope_unreadable'}
    entries = scope.get('entries') if isinstance(scope, dict) else None
    if not isinstance(entries, list):
        return {'allowed': False, 'reason': 'qa_scope_missing'}
    known = {str(value) for value in (room, prepared.peer_label, prepared.account_ref,
                                      agent_context.get('voice_target')) if value}
    moment = time.time()
    for entry in entries:
        if not isinstance(entry, dict) or not entry.get('promote_guest'):
            continue
        if entry.get('room') != room or entry.get('transport') != transport:
            continue
        participants = entry.get('participants')
        if not isinstance(participants, list) or not participants:
            return {'allowed': False, 'reason': 'qa_promotion_scope_invalid'}
        if not known & {str(item) for item in participants}:
            continue
        expires = entry.get('expires_at')
        if not isinstance(expires, (int, float)) or float(expires) <= moment:
            return {'allowed': False, 'reason': 'qa_scope_expired'}
        return {'allowed': True, 'reason': 'qa_guest_promoted',
                'room': room, 'transport': transport}
    return {'allowed': False, 'reason': 'qa_promotion_no_match'}
