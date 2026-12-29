"""The UserIO question receipt is accepted by the Notice Place PR 48 parser.

`NOTICEPLACE_SRC` points at a Notice Place checkout (commit
930ef17805df397acfb9b30f634edf4ca0e3afc6 or later) whose
notification_center/question_phone.py is run unmodified. Without it the
test is skipped; CI checks out that commit.
"""
from datetime import datetime, timezone
import json
import os
import sqlite3
import sys
import threading

import pytest

from test_question_phone_route import Clock, FakeAsterisk, YES, payload, route

SOURCE = os.environ.get('NOTICEPLACE_SRC', '')


@pytest.fixture
def noticeplace():
    if not SOURCE:
        pytest.skip('NOTICEPLACE_SRC is not set')
    sys.path.insert(0, SOURCE)
    try:
        from notification_center import question_phone
        yield question_phone
    finally:
        sys.path.remove(SOURCE)


class Center:
    """Just the Notice Place center surface QuestionCalls reads."""

    def __init__(self, request_id, attempt_id, call_id, actor, state='active'):
        self._lock = threading.RLock()
        self._connection = sqlite3.connect(':memory:', check_same_thread=False)
        self._connection.row_factory = sqlite3.Row
        self._connection.execute(
            'CREATE TABLE question_phone_calls (request_id TEXT PRIMARY KEY, attempt_id TEXT UNIQUE, '
            "state TEXT, created_at REAL, next_attempt_at REAL, call_id TEXT, deadline REAL, actor TEXT, "
            "reason TEXT DEFAULT '', readback_started_at REAL)")
        self._connection.execute('INSERT INTO question_phone_calls VALUES (?,?,?,?,?,?,?,?,?,?)',
                                 (request_id, attempt_id, state, 0, 0, call_id, 2000, actor, '', None))
        self.request = {'id': request_id, 'state': 'pending', 'kind': 'user', 'mode': 'choice',
                        'native_session_id': 'fixture-session', 'recipient': 'fixture-owner',
                        'allowed_actors': [actor], 'incident_id': None, 'message': 'Deploy the fix now?',
                        'choices': [{'value': 'yes'}, {'value': 'no'}]}
        self.preferences = {'enabled': True, 'approval_ref': 'fixture-approval', 'locale': 'ru-RU',
                            'target_ref': 'agentcall.configured_owner', 'actor': actor}

    def get_human_request_from_telegram(self, request_id):
        return dict(self.request)

    def get_runtime_setting(self, key, default):
        return json.dumps(self.preferences)

    def state(self, request_id):
        return self._connection.execute('SELECT state, call_id FROM question_phone_calls WHERE request_id=?',
                                        (request_id,)).fetchone()


def test_confirmed_receipt_completes_the_noticeplace_question(tmp_path, noticeplace):
    clock = Clock(); phone = FakeAsterisk(clock, [{'kind': 'input', 'method': 'dtmf', 'value': '2'}, YES])
    r = route(tmp_path, phone, clock)
    admitted = r.admit(payload())
    receipt = r.dial('att-1')['receipt']
    center = Center('req-1', 'att-1', admitted['call_id'], receipt['actor'])
    completed = []

    def complete(_center, request, value, actor, channel):
        completed.append((request['id'], value, actor, channel))
        return {'accepted': True, 'state': 'resolved', 'value': value}

    calls = noticeplace.QuestionCalls(center, phone=None, guard=lambda request: True, complete=complete)
    assert calls.handle_event(receipt) is True
    assert completed == [('req-1', 'no', receipt['actor'], 'phone')]
    assert center.state('req-1')['state'] == 'completed'


def test_unconfirmed_and_unknown_never_complete_noticeplace(tmp_path, noticeplace):
    clock = Clock()
    phone = FakeAsterisk(clock, [YES, {'kind': 'silence'}, {'kind': 'silence'}, {'kind': 'silence'}])
    r = route(tmp_path, phone, clock)
    admitted = r.admit(payload())
    receipt = r.dial('att-1')['receipt']
    center = Center('req-1', 'att-1', admitted['call_id'], 'fixture-owner')
    calls = noticeplace.QuestionCalls(center, phone=None, guard=lambda request: True,
                                      complete=lambda *a: pytest.fail('must not complete'))
    assert calls.handle_event(receipt) is False
    assert center.state('req-1')['state'] == 'fallback'


def test_readback_by_attempt_key_reconciles_in_noticeplace(tmp_path, noticeplace):
    clock = Clock(); phone = FakeAsterisk(clock)
    r = route(tmp_path, phone, clock)
    admitted = r.admit(payload())
    center = Center('req-1', 'att-1', None, 'fixture-owner', state='reconciliation_pending')

    class Phone:
        question_readback = staticmethod(r.readback)

    calls = noticeplace.QuestionCalls(center, Phone(), guard=lambda request: True,
                                      clock=lambda: datetime.fromtimestamp(clock(), timezone.utc))
    assert calls.run_once() is True
    assert tuple(center.state('req-1')) == ('sent', admitted['call_id'])
    assert not phone.originated
