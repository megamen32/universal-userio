"""One SQLite connection serves every request thread, so each use needs the store lock."""

import time

from test_task_mandate_outbox import (  # noqa: F401  (case is a fixture)
    ACCOUNT, ACTOR, PROVIDER, PURPOSE, TASK, case, draft, reserve, send,
)
from universal_userio.task_mandates import TaskMandates


class LockedConnection:
    """Record every statement that runs while the calling thread lacks the lock."""

    def __init__(self, connection, lock):
        self._real, self._store_lock, self.unlocked = connection, lock, []

    def execute(self, sql, *values):
        if not self._store_lock._is_owned():
            self.unlocked.append(sql)
        return self._real.execute(sql, *values)

    def __enter__(self):
        return self._real.__enter__()

    def __exit__(self, *error):
        return self._real.__exit__(*error)

    def __getattr__(self, name):
        return getattr(self._real, name)


def test_a_mandated_send_never_reads_the_shared_connection_unlocked(case):  # noqa: F811
    store, owner, service, _catalog, outbox, _qualification, _mandate, _authority = case
    store._connection = guard = LockedConnection(store._connection, store._lock)
    qualification = service.qualify_task_contact(
        issuer=owner, task_id=TASK, actor_id=ACTOR,
        contact_ref="contact-ref", account_ref=ACCOUNT,
    )
    TaskMandates(store, service._task_contact_qualification).issue(
        issuer=owner, task_id=TASK, actor_id=ACTOR, account_ref=ACCOUNT,
        channel=PROVIDER, qualification_ids=[qualification["qualification_id"]],
        purpose=PURPOSE, max_sends=1, expires_at=time.time() + 3600,
    )
    reserve(case)
    draft(case)

    assert send(case).status == "approved"
    assert len(outbox.calls) == 1
    assert guard.unlocked == []
