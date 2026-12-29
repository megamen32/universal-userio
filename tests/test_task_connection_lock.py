"""One SQLite connection serves every request thread, so each use needs the store lock."""

import time

from test_task_mandate_outbox import (  # noqa: F401  (case is a fixture)
    ACCOUNT, ACTOR, PROVIDER, PURPOSE, TASK, case, draft, reserve, send,
)
from universal_userio.task_mandates import TaskMandates
from connection_lock_probe import LockedConnection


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


def test_relay_approval_read_is_locked():
    from types import SimpleNamespace
    from universal_userio.messenger_relay import RelayMessengerProvider

    from universal_userio.store import SQLiteUserIOStore

    store = SQLiteUserIOStore(':memory:')
    with store._lock:
        store._connection.execute('CREATE TABLE IF NOT EXISTS messenger_actions(user_id TEXT, id TEXT, hash TEXT, status TEXT)')
        store._connection.execute('INSERT INTO messenger_actions(user_id, id, hash, status) VALUES (?, ?, ?, ?)',
                                  ('user', 'action', 'wrong', 'sending'))
    guard = LockedConnection(store._connection, store._lock)
    store._connection = guard
    provider = RelayMessengerProvider(service=SimpleNamespace(_store=store),
        base_url='http://unused', token_file='unused', approval_key='key',
        account_ref='telegram:1', authorized_user='user')

    try:
        provider.execute({'account_ref': 'telegram:1', 'user_id': 'user', 'action_id': 'action',
                          'payload': {}, 'source_hash': '', 'peer_id': '', 'conversation_id': '',
                          'source_provider_message_id': '', 'thread_id': '', 'action': '', 'hash': ''})
    except ValueError as error:
        assert str(error) == 'authoritative durable approval missing'
    else:
        raise AssertionError('invalid approval unexpectedly passed')
    assert guard.unlocked == []
