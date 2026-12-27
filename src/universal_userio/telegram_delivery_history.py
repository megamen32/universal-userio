"""Exact, read-only Telegram history evidence for an uncertain text delivery."""
from __future__ import annotations

import math
import hashlib
import time


# A fresh attempt may be retried when the provider proves it never arrived.
# Older claims are historical intents and are never resent automatically.
RETRY_HORIZON_SECONDS = 6 * 3600
RETRY_GRACE_SECONDS = 120


def retry_horizon(draft_id: str) -> int:
    # Clients can take over recovery after 920s; leave room for the last request.
    return 900 if draft_id.startswith('draft_web_') else RETRY_HORIZON_SECONDS


def connector_history_page(chat: dict, account_ref: str, peer_id: str) -> dict:
    """Shape one account-scoped connector chat read into native history evidence.

    Bodies and timestamps come from the connector's fresh native overlay, so a
    stale retained mirror never becomes the delivery authority.
    """
    messages = chat.get('messages') if isinstance(chat, dict) else None
    if (not isinstance(messages, list) or str(chat.get('peer_id')) != peer_id
            or chat.get('account_ref', account_ref) != account_ref):
        return {}
    ids: list[int] = []
    records: list[dict] = []
    for message in messages:
        if not isinstance(message, dict) or not isinstance(message.get('body'), str):
            return {}
        prefix, _, native = str(message.get('message_id') or '').rpartition(':')
        if prefix != f'{account_ref}|{peer_id}' or not native.isdigit() or not 0 < int(native) <= 2147483647:
            return {}
        ids.append(int(native))
        body = message.get('body')
        records.append({'message_id': int(native), 'date': float(message.get('received_at') or 0),
                        'outgoing': message.get('outgoing') is True or message.get('direction') == 'outgoing',
                        'body_sha256': hashlib.sha256(str(body or '').encode('utf-8')).hexdigest(),
                        'edited': bool(message.get('edited') or message.get('edited_at')),
                        'has_attachments': bool(message.get('has_attachments') or message.get('media')),
                        'has_reply_context': bool(message.get('has_reply_context')
                                                  or message.get('provider_reply_to')
                                                  or message.get('provider_thread_id'))})
    return {'account_id': account_ref, 'peer_id': peer_id, 'message_ids': ids,
            'oldest_id': min(ids) if ids else 0, 'has_more': len(ids) >= 50,
            'provider_read_acknowledged': False, 'message_evidence': records}


def resolve_history(store, draft, *, conversation, account_ref, peer_id, reader,
                    user_id, expected_generation, expected_lease_owner, pending=False):
    claim = store.draft_delivery_state(draft.id, user_id=user_id)
    # Telegram dates have whole-second precision; the local claim has fractions.
    start = math.floor(float(claim.get('sending_at') or claim.get('created_at') or 0))
    # Legacy drafts have only a creation lower bound. Never match an arbitrary
    # identical message from before the claim or from many days afterwards.
    end = start + (3600 if claim.get('sending_at') else 86400)
    context = store.telegram_delivery_history_context(
        draft.id, user_id=user_id, account_ref=account_ref, peer_id=peer_id, after=end)
    prior = claim.get('evidence', {}).get('history', {})
    cursor = prior.get('cursor_before_id', 0) if prior.get('generation') == expected_generation else 0
    before_id = cursor or context['before_id']
    evidence = {'account_ref': account_ref, 'peer_id': peer_id,
                'generation': expected_generation, 'window_start': start, 'window_end': end,
                'cursor_before_id': 0, 'reason': 'no_exact_match'}

    def unknown(reason):
        evidence['reason'] = reason
        store.mark_draft_delivery_state(
            draft.id, 'legacy_unknown', user_id=user_id,
            expected_generation=expected_generation, expected_lease_owner=expected_lease_owner)
        return {'resolution': 'unknown', 'draft_id': draft.id, 'status': claim['status'],
                'reason': 'provider_history_' + reason, 'retry_allowed': False,
                'evidence': {'history': evidence}}

    if context['competing_draft']:
        return unknown('competing_draft')
    page = reader(account_ref=account_ref, peer_id=peer_id, limit=100, before_id=before_id)
    if (not isinstance(page, dict) or page.get('account_id') != account_ref
            or str(page.get('peer_id')) != peer_id
            or page.get('provider_read_acknowledged') is not False):
        return unknown('receipt_identity_or_freshness_missing')
    ids = page.get('message_ids')
    if (not isinstance(ids, list) or len(ids) > 100
            or any(type(i) is not int or not 0 < i <= 2147483647 for i in ids)
            or len(set(ids)) != len(ids)):
        return unknown('receipt_message_ids_missing')
    matches = []
    text_candidates = 0
    dates = []
    records = page.get('message_evidence')
    if (not isinstance(records, list) or len(records) != len(ids)
            or any(not isinstance(m, dict) for m in records)
            or {m.get('message_id') for m in records} != set(ids)):
        return unknown('fresh_payload_fingerprints_missing')
    expected_hash = hashlib.sha256(draft.body.encode('utf-8')).hexdigest()
    for message in records:
        native_id = message['message_id']
        # Fingerprints are calculated directly from GetHistory's native objects.
        # A retained mirror may have an old body, so it is never the authority.
        mid = f'{account_ref}|{peer_id}:{native_id}'
        timestamp = float(message.get('date') or 0)
        if (not math.isfinite(timestamp) or timestamp <= 0 or
                len(str(message.get('body_sha256') or '')) != 64):
            return unknown('invalid_payload_fingerprint')
        dates.append(timestamp)
        if (message.get('body_sha256') == expected_hash and start <= timestamp <= end):
            text_candidates += 1
        if (message.get('outgoing') is True and message.get('body_sha256') == expected_hash
                and start <= timestamp <= end and message.get('edited') is False
                and message.get('has_attachments') is False and message.get('has_reply_context') is False):
            matches.append(mid)
    evidence['fetched_message_count'] = len(ids)
    if len(matches) > 1:
        return unknown('duplicate_exact_matches')
    if len(matches) == 1:
        mid = matches[0]
        receipt = 'telegram-history:' + mid
        applied = store.approve_reconciled_delivery(
            draft.id, receipt, user_id=user_id, expected_generation=expected_generation,
            expected_lease_owner=expected_lease_owner, expected_text=draft.body,
            expected_conversation_id=draft.conversation_id)
        if not applied['applied']:
            return unknown('attempt_or_payload_changed')
        evidence.update(reason='exact_outgoing_match', matched_message_id=mid,
                        body_sha256=expected_hash, proof_source='fresh_native_provider_payload')
        return {'resolution': 'delivered', 'draft_id': draft.id, 'status': applied['status'],
                'receipt': receipt, 'reason': 'provider_history_exact_outgoing_match',
                'retry_allowed': False, 'evidence': {'history': evidence}}
    oldest = page.get('oldest_id')
    if (page.get('has_more') is True and type(oldest) is int and 0 < oldest <= 2147483647
            and (not before_id or oldest < before_id) and dates and min(dates) > start):
        evidence['cursor_before_id'] = oldest
        return unknown('scan_incomplete')
    if page.get('has_more') is not False and not (
            page.get('has_more') is True and dates and min(dates) < start):
        return unknown('scan_incomplete')
    evidence['reason'] = 'no_exact_match'
    if text_candidates or any(
            m.get('outgoing') is True and timestamp >= start - 5 and
            (m.get('edited') is not False or m.get('body_sha256') == expected_hash)
            for m, timestamp in zip(records, dates)):
        return unknown('no_exact_match')
    if pending:
        return unknown('submission_pending')
    if time.time() - float(claim['sending_at'] or start) > retry_horizon(draft.id):
        # A claim from days ago is a historical intent, not a fresh attempt:
        # it must never be resent automatically.
        return unknown('stale_claim_not_retried')
    if not claim['sending_at'] or time.time() - claim['sending_at'] < RETRY_GRACE_SECONDS:
        return unknown('wait_for_original')
    if (not draft.body or store.draft_media_ids(draft.id, user_id=user_id)
            or store.draft_reply_anchor(draft.id, user_id=user_id)
            or store.draft_attachment_snapshot(draft.id, user_id=user_id)):
        return unknown('unsupported_retry_payload')
    if expected_generation == 1:
        if not expected_lease_owner:
            return unknown('awaiting_worker_readback')
        # Keep the draft immutable until the worker atomically claims attempt two.
        evidence.update(body_sha256=expected_hash, conversation_id=draft.conversation_id)
        return {'resolution': 'retry_ready', 'draft_id': draft.id, 'status': claim['status'],
                'reason': 'provider_history_absent', 'retry_allowed': False,
                'evidence': {'history': evidence}}
    released = store.release_reconciled_delivery(
        draft.id, user_id=user_id, expected_generation=expected_generation,
        reason='provider_history_absent', expected_lease_owner=expected_lease_owner)
    if released['applied']:
        return {'resolution': 'not_submitted', 'draft_id': draft.id, 'status': released['status'],
                'reason': 'provider_history_absent_released_for_retry', 'retry_allowed': True,
                'evidence': {'history': evidence}}
    return unknown('no_exact_match')
