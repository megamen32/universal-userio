"""Pure exact membership readback proof, not authority to mutate a group."""
import re

from .rust_core_binding import valid_read


def verified_member_readback(operation, peer_id, participant_id, conversation_kind,
                             ban_on_supergroup, result, *, evaluator=None):
    if evaluator is not None:
        return valid_read(evaluator, 'telegram_member.validate_readback', {
            'operation': operation, 'peer_id': peer_id, 'participant_id': participant_id,
            'conversation_kind': conversation_kind, 'ban_on_supergroup': ban_on_supergroup,
            'result': result})
    # REMOVE_AFTER 2027-03-21: remove Python reference after compiled membership
    # readback and existing connector parity; do not remove caller scope or claims.
    if (operation not in ('group_invite', 'group_remove') or type(result) is not dict
            or type(peer_id) is not str or not re.fullmatch(r'-[1-9][0-9]*', peer_id)
            or type(participant_id) is not str or not re.fullmatch(r'[1-9][0-9]*', participant_id)
            or type(ban_on_supergroup) is not bool
            or result.get('status') != 'complete' or result.get('readback_verified') is not True
            or result.get('peer_id') != peer_id or result.get('participant_id') != participant_id):
        return False
    # Historical invite envelopes without kind still prove exact membership.
    # Removal without a kind cannot distinguish disappearance from required ban.
    if conversation_kind is None:
        return (operation == 'group_invite' and result.get('conversation_kind') in (None, 'group', 'channel')
                and result.get('effect') is None)
    if conversation_kind not in ('group', 'channel') or result.get('conversation_kind') != conversation_kind:
        return False
    if operation == 'group_remove' and conversation_kind == 'channel':
        return ban_on_supergroup and result.get('effect') == 'ban'
    return result.get('effect') is None
