"""Synthetic public MCP mutation/authoritative read boundaries; no providers."""
from test_messenger import case, dispatch, proposal


def setup_effect(case, *, lost_ack=False, crash_before_effect=False):
    provider = case[2]
    written = []
    reads = []
    visible = [False]

    def execute(envelope):
        if crash_before_effect:
            raise TimeoutError("before effect, no proof")
        result = {'account_ref': envelope['account_ref'], 'peer_id': envelope['peer_id'],
                  'provider_message_id': '900719925474099311', 'receipt': 'owned-receipt'}
        written.append((envelope['action_id'], result))
        if lost_ack:
            raise TimeoutError("after effect")
        return result

    def readback(envelope, receipt):
        reads.append((envelope['action_id'], receipt))
        if visible[0] and written and written[0][0] == envelope['action_id']:
            return written[0][1]
        return None

    provider.execute = execute
    provider.readback_mutation = readback
    _, action = proposal(case)
    approval = {'action_id': action['id'], 'expected_hash': action['hash'], 'confirm': True}
    return action, approval, written, reads, visible


def test_ack_saved_pending_authoritative_read(case):
    action, approval, written, reads, visible = setup_effect(case)
    result = dispatch(case, 'approve', approval)
    assert result['ok'], result
    assert result['action']['status'] == 'sending'
    assert result['action']['reconciliation'] == 'pending'
    assert result['action']['receipt']['receipt'] == 'owned-receipt'
    assert len(written) == 1 and len(reads) == 1
    visible[0] = True
    result = dispatch(case, 'get', {'action_id': action['id']})
    assert result['action']['status'] == 'accepted'
    assert result['action']['reconciliation'] == 'verified'
    assert len(written) == 1
    assert reads[-1][1]['receipt'] == 'owned-receipt'


def test_lost_ack_recovers_by_read_never_resubmits(case):
    action, approval, written, reads, visible = setup_effect(case, lost_ack=True)
    visible[0] = True
    dispatch(case, 'approve', approval)
    result = dispatch(case, 'get', {'action_id': action['id']})
    assert result['action']['status'] == 'accepted'
    assert result['action']['receipt']['receipt'] == 'owned-receipt'
    assert len(written) == 1 and len(reads) >= 1
    assert dispatch(case, 'approve', approval)['action']['status'] == 'accepted'
    assert len(written) == 1


def test_no_effect_without_proof_stays_unknown(case):
    action, approval, written, reads, visible = setup_effect(case, crash_before_effect=True)
    dispatch(case, 'approve', approval)
    result = dispatch(case, 'get', {'action_id': action['id']})
    assert result['action']['status'] == 'sending'
    assert result['action']['reconciliation'] == 'pending'
    assert result['action']['receipt'] is None
    assert reads and not written
    dispatch(case, 'approve', approval)
    assert not written
