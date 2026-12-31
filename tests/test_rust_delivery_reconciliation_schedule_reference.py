"""Capture actual legacy automatic Telegram reconciliation timing without I/O."""
from pathlib import Path
from universal_userio.delivery_reconciliation import TelegramDeliveryReconciliationWorker

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-core/tests/fixtures/delivery_reconciliation_schedule.tsv"


def test_actual_legacy_draft_reconciliation_schedule():
    for line in FIXTURE.read_text().splitlines()[1:]:
        attempts, now, next_check, terminal = line.split()
        attempts, now, next_check = int(attempts), float(now), float(next_check)
        claims = []
        released = []
        observed = []

        class FakeStore:
            def claim_due_telegram_delivery_reconciliations(self, **kw):
                claims.append(kw)
                return [{
                    "user_id": "fictional-owner",
                    "id": "fictional-draft",
                    "delivery_attempts": attempts,
                    "delivery_attempt_generation": 1,
                    "status": "delivery_unknown" if attempts >= 6 else "sending",
                }]

            def release_draft_delivery_reconciliation_claim(self, draft_id, **kw):
                released.append((draft_id, kw))

        class FakeService:
            _store = FakeStore()

            def reconcile_draft_delivery(self, draft_id, **kw):
                observed.append((draft_id, kw))
                return {"resolution": "unknown", "status": "delivery_unknown"}

        worker = TelegramDeliveryReconciliationWorker(FakeService(), clock=lambda: now)
        worker.worker_id = "fictional-worker"
        # This test owns only the synthetic draft path, not direct actions.
        worker._run_messenger_once = lambda: 0
        assert worker.run_once() == 1
        assert claims == [{"worker_id": worker.worker_id, "now": now,
                           "limit": 1, "lease_seconds": 120.0}]
        assert observed == [("fictional-draft", {
            "user_id": "fictional-owner", "automatic": True, "provider_history": True,
            "automatic_next_check_at": next_check,
            "automatic_terminal_unknown": terminal == "true",
            "expected_generation": 1, "expected_lease_owner": worker.worker_id,
        })], line
        assert released == [("fictional-draft", {
            "user_id": "fictional-owner", "worker_id": worker.worker_id,
        })]
