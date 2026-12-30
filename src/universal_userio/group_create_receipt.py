"""Pure completion evidence for a registered Telegram group-create receipt.

The caller owns account/operation/request correlation, authorization, durable
claim, provider execution, readback and storage; this never grants a write.
"""
import re

from .rust_core_binding import valid_read


def _positive(value):
    return (type(value) is str and re.fullmatch(r'[1-9][0-9]{0,18}', value) is not None
            and (len(value) < 19 or value <= '9223372036854775807'))


def _ids(values):
    if (type(values) is not list or not all(_positive(v) for v in values)
            or len(set(values)) != len(values)):
        return None
    return set(values)


def verified_completion(title, prepared, result, *, evaluator=None):
    if evaluator is not None:
        return valid_read(evaluator, 'group_create.validate_completion',
                          {'title': title, 'prepared': prepared, 'result': result})
    # REMOVE_AFTER 2027-03-21: retire Python reference after compiled group-create
    # receipt and authorized connector status parity; retain caller authority/claim.
    if type(title) is not str or not title or type(prepared) is not dict or type(result) is not dict:
        return False
    if (prepared.get('operation') != 'group_create' or prepared.get('conversation_kind') != 'group'
            or not _positive(prepared.get('actor_id')) or result.get('actor_id') != prepared['actor_id']
            or result.get('readback_verified') is not True or result.get('title') != title
            or result.get('conversation_kind') != 'group'):
        return False
    peer, status = result.get('peer_id'), result.get('status')
    if type(peer) is not str or not peer.startswith('-') or not _positive(peer[1:]):
        return False
    if status not in ('complete', 'partial'):
        return False
    participants = prepared.get('participants')
    if (type(participants) is not list or not 1 <= len(participants) <= 50
            or not all(type(row) is dict for row in participants)):
        return False
    expected = _ids([row.get('id') for row in participants])
    actual = _ids(result.get('participant_ids'))
    missing = _ids(result.get('missing_invitees'))
    return (expected is not None and prepared['actor_id'] not in expected
            and actual == expected and missing is not None and missing <= expected
            and (status == 'complete') == (not missing))
