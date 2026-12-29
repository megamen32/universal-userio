"""Restart and concurrency proof through actual durable action, no live IO."""
from test_messenger import case, dispatch
from test_messenger_mutation_reconciliation import setup_effect
from universal_userio.delivery_reconciliation import TelegramDeliveryReconciliationWorker
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


def test_worker_recovers_lost_ack_after_service_reopen(case):
    action, approval, written, reads, visible = setup_effect(case, lost_ack=True)
    dispatch(case, 'approve', approval)
    assert len(written)==1
    reopened = SQLiteUserIOStore(case[0]._path)
    service = UserIOService(reopened, object(), object())
    service.messenger_providers = {case[2].account_ref: case[2]}
    try:
        visible[0] = True
        worker = TelegramDeliveryReconciliationWorker(service, clock=lambda: 10**12)
        assert worker.run_once()==1
        # Raw durable DB, before any user status read.
        row = reopened._connection.execute(
            "SELECT status,receipt FROM messenger_actions WHERE id=?",(action['id'],)).fetchone()
        assert row['status']=='accepted' and 'owned-receipt' in row['receipt']
        assert worker.run_once()==0
        assert len(written)==1
    finally:
        reopened.close()


def test_crash_between_effect_and_ack_is_read_only_after_lease_expiry(case):
    import time
    import pytest
    action, approval, written, reads, visible = setup_effect(case, lost_ack=True)
    original=case[2].execute

    def crash(e):
        try:
            original(e)
        except TimeoutError:
            raise SystemExit("synthetic process crash before ACK persisted")

    case[2].execute=crash
    with pytest.raises(SystemExit):
        dispatch(case,'approve',approval)
    assert len(written)==1 and not reads
    worker=TelegramDeliveryReconciliationWorker(case[1],clock=time.time)
    visible[0]=True
    assert worker.run_once()==0  # live writer lease not yet expired
    expiry=case[0]._connection.execute(
        'SELECT lease_until FROM messenger_mutation_readback_schedule WHERE action_id=?',
        (action['id'],)).fetchone()[0]
    worker.clock=lambda:expiry+1
    assert worker.run_once()==1
    assert worker.run_once()==0
    assert len(written)==1 and len(reads)==1
    assert case[0]._connection.execute('SELECT status FROM messenger_actions WHERE id=?',
        (action['id'],)).fetchone()[0]=='accepted'


def test_two_workers_and_get_share_one_reader_lease(case):
    import threading
    action, approval, written, reads, visible=setup_effect(case,lost_ack=True)
    dispatch(case,'approve',approval)
    visible[0]=True
    start, unblock=threading.Event(),threading.Event()
    reader=case[2].readback_mutation

    def blocking_read(e,r):
        start.set()
        assert unblock.wait(5)
        return reader(e,r)

    case[2].readback_mutation=blocking_read
    reopened=SQLiteUserIOStore(case[0]._path)
    service=UserIOService(reopened,object(),object())
    service.messenger_providers={case[2].account_ref:case[2]}
    worker1=TelegramDeliveryReconciliationWorker(case[1],clock=lambda:10**12)
    worker2=TelegramDeliveryReconciliationWorker(service,clock=lambda:10**12)
    done=[]
    thread=threading.Thread(target=lambda:done.append(worker1.run_once()))
    thread.start()
    try:
        assert start.wait(5)
        assert worker2.run_once()==0
        assert dispatch(case,'get',{'action_id':action['id']})['action']['status']=='sending'
    finally:
        unblock.set()
        thread.join(5)
        reopened.close()
    assert done==[1]
    assert len(written)==1 and len(reads)==2  # initial negative, worker positive


def test_worker_never_retries_even_legacy_authorization_and_malicious_negative_receipt(case):
    action,approval,written,reads,visible=setup_effect(case,crash_before_effect=True)
    dispatch(case,'approve',approval)
    provider=case[2]
    attempts=[]
    def read(e,r):
        return {'outcome':'not_applied','account_ref':e['account_ref'],'action_id':e['action_id'],
                'peer_id':e['peer_id'],'provider_message_id':'900719925474099311',
                'receipt':'not-a-positive-receipt'}
    def retry(e):
        attempts.append(e['action_id'])
        result={'account_ref':e['account_ref'],'peer_id':e['peer_id'],
                'provider_message_id':'900719925474099311','receipt':'unexpected-write'}
        written.append((e['action_id'],result))
        return result
    provider.readback_mutation=read
    provider.retry_mutation=retry
    # A row created before migration may still carry the obsolete permission.
    # It must not grant a background process write authority.
    with case[0]._connection:
        case[0]._connection.execute(
            'UPDATE messenger_mutation_readback_schedule SET retry_authorized=1 WHERE action_id=?',
            (action['id'],))
    worker=TelegramDeliveryReconciliationWorker(case[1],clock=lambda:10**12)
    assert worker.run_once()==1
    assert worker.run_once()==0
    assert attempts==[] and written==[]
    state=case[0]._connection.execute('SELECT status,receipt FROM messenger_actions WHERE id=?',
        (action['id'],)).fetchone()
    assert state['status']=='sending' and not state['receipt']


def test_unresolved_worker_backs_off_and_scoped_origin_never_retries(case):
    from dataclasses import replace
    from universal_userio.mcp_dispatch import UserIOToolDispatcher
    action, approval, written, reads, visible=setup_effect(case,crash_before_effect=True)
    scoped=replace(case[0].owner(),token_id='synthetic-revocable-token')
    api=UserIOToolDispatcher(case[0],case[1])
    api.dispatch('userio.messenger.approve',approval,principal=scoped)
    retry_calls=[]
    provider=case[2]
    provider.readback_mutation=lambda e,r:{'outcome':'not_applied',
        'account_ref':e['account_ref'],'action_id':e['action_id']}
    provider.retry_mutation=lambda e:retry_calls.append(e)
    worker=TelegramDeliveryReconciliationWorker(case[1],clock=lambda:10**12)
    assert worker.run_once()==1
    assert worker.run_once()==0
    state=case[0]._connection.execute(
        'SELECT retry_authorized,next_at FROM messenger_mutation_readback_schedule WHERE action_id=?',
        (action['id'],)).fetchone()
    assert state['retry_authorized']==0 and state['next_at']>10**12
    assert not retry_calls


def test_initial_automatic_read_due_in_five_seconds_not_long_backoff(case):
    import time
    action, approval, written, reads, visible=setup_effect(case,lost_ack=True)
    before=time.time()
    dispatch(case,'approve',approval)
    after=time.time()
    row=case[0]._connection.execute(
        'SELECT next_at,checks FROM messenger_mutation_readback_schedule WHERE action_id=?',
        (action['id'],)).fetchone()
    assert row['checks']==1 and before+5<=row['next_at']<=after+5
    worker=TelegramDeliveryReconciliationWorker(case[1],clock=lambda:row['next_at']-.001)
    visible[0]=True
    assert worker.run_once()==0
    worker.clock=lambda:row['next_at']
    assert worker.run_once()==1
    assert worker.run_once()==0
    assert len(written)==1 and len(reads)==2
