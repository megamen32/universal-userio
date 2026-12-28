"""Reconcile claimed sends and retry a proven missing Telegram text once."""

from __future__ import annotations

import logging
import threading
import time
import uuid
from collections.abc import Callable
from dataclasses import replace


_LOG = logging.getLogger(__name__)
DELIVERY_UNKNOWN_AFTER_CHECKS = 6
RETRY_DELAYS_SECONDS = (30.0, 120.0, 600.0, 1800.0, 7200.0)


class TelegramDeliveryReconciliationWorker:
    """Only a leased first attempt with fresh absence evidence can be retried."""

    def __init__(self, service, *, interval_seconds: float = 5.0,
                 clock: Callable[[], float] = time.time):
        self.service = service
        self.store = service._store
        self.interval_seconds = max(1.0, min(float(interval_seconds), 60.0))
        self.clock = clock
        self.worker_id = uuid.uuid4().hex
        self.stop = threading.Event()
        self.thread: threading.Thread | None = None

    def start(self) -> None:
        if self.thread is not None and self.thread.is_alive():
            return
        self.stop.clear()
        self.thread = threading.Thread(target=self.run, name="userio-telegram-delivery-reconcile", daemon=True)
        self.thread.start()

    def close(self) -> None:
        self.stop.set()
        if self.thread is not None:
            self.thread.join(timeout=2)

    def run(self) -> None:
        while not self.stop.is_set():
            try:
                checked = self.run_once()
            except Exception:
                _LOG.exception("Telegram delivery reconciliation iteration failed")
                checked = 0
            if not checked:
                self.stop.wait(self.interval_seconds)

    def run_once(self) -> int:
        claimed = self.store.claim_due_telegram_delivery_reconciliations(
            worker_id=self.worker_id, now=self.clock(), limit=1, lease_seconds=120.0,
        )
        checked = 0
        for item in claimed:
            user_id = str(item["user_id"])
            draft_id = str(item["id"])
            try:
                attempts = int(item.get("delivery_attempts") or 0)
                check_number = attempts + 1
                # `delivery_unknown` is a user-facing uncertainty state, not
                # an automatic-reconciliation stop. Keep checking the same
                # attempt at the capped interval until a definitive journal
                # receipt/refusal resolves it.
                terminal = check_number >= DELIVERY_UNKNOWN_AFTER_CHECKS
                delay = RETRY_DELAYS_SECONDS[min(attempts, len(RETRY_DELAYS_SECONDS) - 1)]
                next_check = self.clock() + delay
                result = self.service.reconcile_draft_delivery(
                    draft_id, user_id=user_id, automatic=True, provider_history=True,
                    automatic_next_check_at=next_check,
                    automatic_terminal_unknown=terminal,
                    expected_generation=int(item["delivery_attempt_generation"]),
                    expected_lease_owner=self.worker_id,
                )
                checked += 1
                if result.get('resolution') == 'retry_ready' and self.store.send_enabled(user_id=user_id):
                    self.service.approve(draft_id, user_id=user_id, retry_worker=self.worker_id)
                _LOG.info(
                    "Checked Telegram delivery attempt draft=%s resolution=%s state=%s",
                    draft_id, result.get("resolution"), result.get("status"),
                )
            except Exception:
                _LOG.exception("Telegram delivery check failed for an owned draft")
            finally:
                self.store.release_draft_delivery_reconciliation_claim(
                    draft_id, user_id=user_id, worker_id=self.worker_id,
                )
        # Share the already-running reconciliation loop. One due direct
        # action per iteration, independently leased from the draft queue.
        checked += self._run_messenger_once()
        return checked

    def _run_messenger_once(self):
        from .messenger import Messenger
        from .mutation_readback_schedule import claim_due, release

        lease_owner='readback:'+self.worker_id
        item=claim_due(self.store,lease_owner,self.clock())
        if item is None:
            return 0
        user_id,action_id=item['user_id'],item['action_id']
        try:
            principal=self.store.user(user_id)
            if principal is None or principal.user_id!=user_id:
                return 1
            allow_retry=bool(item['retry_authorized'])
            # Read under the exact owning user, not the global service owner.
            # Only a persisted unscoped approval permits checking retry policy.
            api=Messenger(self.store,self.service,
                          principal if allow_retry else replace(principal,read_only=True))
            action=api.get(action_id)
            api._readback_action(action,allow_retry=allow_retry,
                                 lease_owner=lease_owner,clock=self.clock,
                                 retry_guard=lambda: api._background_retry_allowed(action))
        except Exception as error:
            _LOG.info("Direct mutation readback unavailable (%s)",type(error).__name__)
        finally:
            # Also release on missing user / denied read before the API runs.
            release(self.store,user_id,action_id,lease_owner,self.clock())
        return 1
