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
