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
    provider.supports_mutation_readback = lambda envelope: True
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
    assert result['action']['receipt'] is None
    assert result['action']['pending_receipt']['receipt'] == 'owned-receipt'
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


def test_negative_read_result_never_dispatches_a_generic_retry(case):
    provider = case[2]
    attempts = []
    retry_calls = []
    def execute(envelope):
        attempts.append(envelope['action_id'])
        raise TimeoutError("known transport lost connection")
    # Artificial/malicious result: even a receipt-shaped negative result is
    # not proof of success or authorization to mutate. No production provider
    # declares a generic retry; native idempotency remains provider-owned.
    def readback(envelope, receipt):
        return {'outcome':'not_applied','account_ref':envelope['account_ref'],
                'action_id':envelope['action_id'],'peer_id':envelope['peer_id'],
                'provider_message_id':'900719925474099311','receipt':'not-a-positive-receipt'}
    def retry(envelope):
        retry_calls.append(envelope['action_id'])
        return {'account_ref':envelope['account_ref'],'peer_id':envelope['peer_id'],
                'provider_message_id':'900719925474099311','receipt':'unexpected-retry'}
    provider.execute=execute
    provider.supports_mutation_readback=lambda envelope: True
    provider.readback_mutation=readback
    provider.retry_mutation=retry
    _,action=proposal(case)
    approval={'action_id':action['id'],'expected_hash':action['hash'],'confirm':True}
    for result in (dispatch(case,'approve',approval),dispatch(case,'get',{'action_id':action['id']}),
                   dispatch(case,'approve',approval)):
        assert result['ok'] and result['action']['status']=='sending'
        assert result['action']['reconciliation']=='pending'
        assert result['action']['receipt'] is None
    assert attempts==[action['id']] and retry_calls==[]


def test_pending_ack_survives_reopen_and_wrong_identity_is_not_success(case):
    from universal_userio.service import UserIOService
    from universal_userio.store import SQLiteUserIOStore
    action, approval, written, reads, visible = setup_effect(case)
    started = dispatch(case, 'approve', approval)
    assert started['action']['status']=='sending'
    # Independent service/store connection; no process-local state in core.
    reopened = SQLiteUserIOStore(case[0]._path)
    service = UserIOService(reopened, object(), object())
    provider = case[2]
    service.messenger_providers = {provider.account_ref: provider}
    next_case = (reopened, service, provider, *case[3:])
    reader = provider.readback_mutation
    try:
        provider.readback_mutation = lambda e, r: {**written[0][1], 'account_ref':'foreign'}
        assert dispatch(next_case, 'get', {'action_id':action['id']})['action']['status']=='sending'
        provider.readback_mutation = lambda e, r: {**written[0][1], 'provider_message_id':'123'}
        assert dispatch(next_case, 'get', {'action_id':action['id']})['action']['status']=='sending'
        provider.readback_mutation = reader
        visible[0] = True
        got = dispatch(next_case, 'get', {'action_id':action['id']}, readonly=True)
        assert got['action']['status']=='accepted'
        assert got['action']['reconciliation']=='verified'
        assert len(written)==1
    finally:
        reopened.close()


def test_acknowledgement_is_not_counter_read_verification(case):
    action, approval, written, reads, visible = setup_effect(case)
    case[2].authoritative_mutation_ack = lambda e, receipt: True
    result = dispatch(case, 'approve', approval)
    assert result['action']['status']=='accepted'
    assert result['action']['reconciliation']=='acknowledged'
    assert len(written)==1 and len(reads)==1


def test_read_only_status_never_retries_even_with_native_negative_proof(case):
    action, approval, written, reads, visible = setup_effect(case, crash_before_effect=True)
    provider = case[2]
    dispatch(case, 'approve', approval)
    retry_calls = []
    provider.readback_mutation = lambda e,r: {'outcome':'not_applied',
        'account_ref':e['account_ref'],'action_id':e['action_id']}
    provider.retry_mutation = lambda e: retry_calls.append(e)
    result = dispatch(case, 'get', {'action_id':action['id']}, readonly=True)
    assert result['action']['status']=='sending'
    assert not retry_calls
