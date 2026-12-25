"""Pure validation of opt-in, exact Telegram terminal receipts."""
from __future__ import annotations

import re
import uuid

DISCARD_RECEIPT = 'telegram-relay-discard-fenced-v1'


def _long(value, *, positive=False):
    return (isinstance(value, str) and re.fullmatch(r'-?(0|[1-9][0-9]{0,18})', value)
            and -(2**63) <= int(value) < 2**63 and (not positive or int(value) > 0))


def relay_call_peer(record, result):
    """Bind the original requestCall reply to the configured caller and target."""
    if (not isinstance(result, dict) or result.get('type') not in
            {'phoneCallWaiting', 'phoneCallAccepted', 'phoneCall'}
            or result.get('admin_id') != record['account_ref'].split(':',1)[1]
            or result.get('participant_id') != record['target']
            or not _long(result.get('id'), positive=True)
            or not _long(result.get('access_hash'))):
        raise ValueError('Telegram request receipt does not match its admission')
    return {'id':result['id'], 'access_hash':result['access_hash']}


def _expected_discard(record, provider_id, rpc_id):
    return dict(receipt_type=DISCARD_RECEIPT, admission_id=record['admission_id'],
                account_id=record['account_ref'], recipient_id=record['target'],
                call_id=provider_id, request_id=rpc_id, discarded=True)


def validated_discard(record, provider_id, rpc_id, result):
    """Do not accept extra/unknown fields, boolean substitutes or another call."""
    expected = _expected_discard(record, provider_id, rpc_id)
    if (isinstance(result,dict) and type(result.get('discarded')) is bool
            and result == expected and _long(provider_id, positive=True)):
        return dict(expected, owner_user_id=record['owner_user_id'],
                    noticeplace_request_id=record['request_id'],
                    store_generation=record['store_generation'])
    return None


def terminal_missed_proof(record):
    """Read only an exact, admission-bound durable proof; never infer from status."""
    receipt = record.get('relay_terminal_missed')
    if (not isinstance(receipt,dict) or type(receipt.get('discarded')) is not bool
            or record.get('status') != 'unanswered' or record.get('answered') is not False
            or record.get('relay_status') not in {'ACCEPTED','CLOSED'}
            or record.get('relay_reconciliation') in {'pending','unavailable'}):
        return False
    try:
        owner, request_id = record['owner_user_id'], record['request_id']
        identity = str(uuid.uuid5(uuid.NAMESPACE_URL, 'userio:telegram:'+owner+':'+request_id))
        if (record.get('call_id') != identity or record.get('admission_id') != identity
                or not re.fullmatch(r'[0-9a-f]{32}', record['store_generation'])):
            return False
        provider_id, rpc_id = record['provider_call_id'], record['relay_discard_request_id']
        if not (_long(provider_id, positive=True) and isinstance(rpc_id,str)
                and re.fullmatch(r'rpc-[0-9]{8,19}',rpc_id)):
            return False
        expected = dict(_expected_discard(record, provider_id, rpc_id),
                        owner_user_id=owner, noticeplace_request_id=request_id,
                        store_generation=record['store_generation'])
        return receipt == expected
    except (KeyError, TypeError, ValueError):
        return False
