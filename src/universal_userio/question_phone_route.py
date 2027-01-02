"""Durable owner question calls over an injected Asterisk adapter.

Order of effects for one attempt: admit (insert, no dial) -> claim
(``admitted`` -> ``dialling`` in one conditional UPDATE, with the internal
clock checked against the exclusive ``not_after``) -> originate -> dialogue
-> one terminal write. A found ``dialling``/``in_call`` that this process does
not own reads as unknown and is never dialled again. Terminal rows are
frozen by a trigger. Off by default; the production adapter is
question_phone_gateway.GatewayAdapter (the one AgentCall phone gateway).

Adapter port (fake in tests): ``originate(spec)`` returns
``{'outcome': 'answered', 'handle': h}``, ``{'outcome': 'no_answer'}`` or
``{'outcome': 'refused'}``; ``h.say(text)``, ``h.listen() -> event`` and
``h.hangup()``. Anything else, or an exception, ends as unknown.
"""
from __future__ import annotations

import json
import os
from pathlib import Path
import sqlite3
import threading
import time
import uuid

from .question_call_core import (NOT_READY, PROTOCOL, Config, Conflict, Intent, Refused, TERMINAL, Talk,
                                 call_id_for, config_from_env, config_ready, digest, never_admitted, opening,
                                 selected_dialogue, step)
from .rust_core_binding import configured_read_evaluator
from .question_readback import select_question_readback
from .question_admission import selected_question_admission

MAX_EVENTS = 24
_SCHEMA = f"""
CREATE TABLE IF NOT EXISTS question_calls (
    request_id TEXT PRIMARY KEY, attempt_id TEXT UNIQUE NOT NULL, call_id TEXT UNIQUE NOT NULL,
    digest TEXT NOT NULL, intent TEXT NOT NULL, store_generation TEXT NOT NULL, not_after REAL NOT NULL,
    admitted_at REAL NOT NULL, status TEXT NOT NULL, owner TEXT, claimed_at REAL,
    reason TEXT NOT NULL DEFAULT '', receipt TEXT);
CREATE TRIGGER IF NOT EXISTS question_calls_frozen BEFORE UPDATE ON question_calls
WHEN OLD.status IN ({','.join(repr(s) for s in TERMINAL)})
BEGIN SELECT RAISE(ABORT, 'question call is final'); END;
"""


class _Tx:
    """BEGIN IMMEDIATE ... COMMIT around one short block, then close."""

    def __init__(self, db): self.db = db

    def __enter__(self):
        self.db.execute('BEGIN IMMEDIATE')
        return self.db

    def __exit__(self, kind, *_):
        try:
            self.db.execute('COMMIT' if kind is None else 'ROLLBACK')
        finally:
            self.db.close()


def _intent_json(intent: Intent) -> dict:
    return {**intent.__dict__, 'choices': [list(c) for c in intent.choices]}


def _intent(row) -> Intent:
    data = json.loads(row['intent'])
    return Intent(**{**data, 'choices': tuple(tuple(c) for c in data['choices'])})


class QuestionCallStore:
    """SQLite ledger shared by every process that points at the same file."""

    def __init__(self, path):
        self.path = str(path)
        db = sqlite3.connect(self.path, timeout=30)
        try:
            db.executescript(_SCHEMA)
        finally:
            db.close()

    def _db(self):
        db = sqlite3.connect(self.path, timeout=30, isolation_level=None)
        db.row_factory = sqlite3.Row
        return _Tx(db)

    def admit(self, intent: Intent, now: float):
        row = (intent.request_id, intent.attempt_id, call_id_for(intent), digest(intent),
               json.dumps(_intent_json(intent), ensure_ascii=False), intent.store_generation,
               intent.not_after, now, 'admitted')
        with self._db() as db:
            db.execute('INSERT OR IGNORE INTO question_calls (request_id, attempt_id, call_id, digest, intent, '
                       'store_generation, not_after, admitted_at, status) VALUES (?,?,?,?,?,?,?,?,?)', row)
            found = db.execute('SELECT * FROM question_calls WHERE request_id=? OR attempt_id=?',
                               (intent.request_id, intent.attempt_id)).fetchall()
        if len(found) != 1 or found[0]['digest'] != row[3]:
            raise Conflict('question request conflict')
        return found[0]

    def get(self, attempt_id):
        with self._db() as db:
            return db.execute('SELECT * FROM question_calls WHERE attempt_id=?', (attempt_id,)).fetchone()

    def due(self):
        with self._db() as db:
            return [r['attempt_id'] for r in db.execute(
                "SELECT attempt_id FROM question_calls WHERE status='admitted' ORDER BY admitted_at, rowid")]

    def claim(self, attempt_id, owner, now, generation) -> bool:
        """Exactly one process moves admitted -> dialling, and only before not_after."""
        with self._db() as db:
            return db.execute("UPDATE question_calls SET status='dialling', owner=?, claimed_at=? "
                              "WHERE attempt_id=? AND status='admitted' AND not_after>? AND store_generation=?",
                              (owner, now, attempt_id, now, generation)).rowcount == 1

    def move(self, attempt_id, owner, frm, to) -> bool:
        with self._db() as db:
            return db.execute('UPDATE question_calls SET status=? WHERE attempt_id=? AND status=? AND owner=?',
                              (to, attempt_id, frm, owner)).rowcount == 1

    def finish(self, attempt_id, state, receipt, reason='', *, owner=None, frm=('dialling', 'in_call')) -> bool:
        """One terminal write; a later event finds a frozen row and changes nothing."""
        marks = ','.join('?' * len(frm))
        owned = ' AND owner=?' if owner else ''
        with self._db() as db:
            return db.execute(f'UPDATE question_calls SET status=?, receipt=?, reason=? '
                              f'WHERE attempt_id=? AND status IN ({marks}){owned}',
                              (state, json.dumps(receipt, ensure_ascii=False) if receipt else None, reason,
                               attempt_id, *frm, *((owner,) if owner else ()))).rowcount == 1


def _adapter_ready(adapter) -> bool:
    """An adapter with ``ready()`` must prove it can place and hold the call now."""
    check = getattr(adapter, 'ready', None)
    if check is None:
        return True
    try:
        return check() is True
    except Exception:
        return False


class QuestionCallRoute:
    def __init__(self, database, adapter, config: Config, *, clock=time.time):
        self.store, self.adapter, self.config, self.clock = QuestionCallStore(database), adapter, config, clock
        self.owner = str(uuid.uuid4())  # this process's dial claims
        self._drain = threading.Lock()

    def readiness(self) -> dict:
        if not config_ready(self.config) or self.adapter is None or not _adapter_ready(self.adapter):
            return {'ready': False, 'dial_deadline': False, 'confirmed_answer': False, 'reason': NOT_READY}
        return {'ready': True, 'dial_deadline': True, 'confirmed_answer': True, 'protocol': PROTOCOL}

    def admit(self, payload) -> dict:
        """Store one attempt or return the same one; never dials."""
        if self.adapter is None:
            raise Refused('question_phone_disabled')
        intent = selected_question_admission(payload, self.config)
        projection = select_question_readback()
        return {'ok': True, **self._view(self.store.admit(intent, self.clock()), projection)}

    def readback(self, attempt_id) -> dict:
        """Query only, by attempt key."""
        return self._view(self.store.get(attempt_id)) or never_admitted(str(attempt_id))

    def _view(self, row, projection=None):
        if row is None:
            return None
        return (projection or select_question_readback())(row, owned=row['owner'] == self.owner)

    def drain(self):
        """Dial queued attempts in order; each claim re-checks not_after."""
        with self._drain:
            for attempt_id in self.store.due():
                self.dial(attempt_id)

    def close_unservable(self):
        """Finish waiting attempts that can no longer be dialled; never dials.

        Used when the route is enabled but its configuration is incomplete:
        an attempt of another store generation, or past not_after, must still
        reach a terminal state instead of staying "admitted" forever.
        """
        with self._drain:
            now = self.clock()
            for attempt_id in self.store.due():
                row = self.store.get(attempt_id)
                reason = ('store_generation_changed' if row['store_generation'] != self.config.store_generation
                          else 'not_after_passed' if now >= row['not_after'] else '')
                if reason:
                    # Use the same selected, bound receipt as the ordinary dial
                    # path. No provider is invoked while closing an old row.
                    from .question_terminal_receipt import select_question_receipt
                    receipt_for = select_question_receipt()
                    self.store.finish(attempt_id, 'not_dialled', receipt_for(_intent(row), row['call_id'], 'not_dialled'),
                                      reason, frm=('admitted',))

    def dial(self, attempt_id) -> dict:
        row = self.store.get(attempt_id)
        if row is None:
            return never_admitted(str(attempt_id))
        projection = select_question_readback()
        view = self._view(row, projection)
        if row['status'] != 'admitted' or view['state'] != 'admitted':
            return view
        # Bind the actual terminal receipt producer before claiming or dialing.
        from .question_terminal_receipt import select_question_receipt
        receipt_for = select_question_receipt()
        if not self.config.enabled:
            self.store.finish(attempt_id, 'not_dialled', receipt_for(_intent(row), row['call_id'], 'not_dialled'), 'disabled', frm=('admitted',))
            return self._view(self.store.get(attempt_id), projection) or never_admitted(str(attempt_id))
        intent, now = _intent(row), self.clock()
        if self.store.claim(attempt_id, self.owner, now, self.config.store_generation):
            self._call(intent, row['call_id'], receipt_for)
        else:
            reason = ('store_generation_changed' if row['store_generation'] != self.config.store_generation
                      else 'not_after_passed' if now >= row['not_after'] else '')
            if reason:
                self.store.finish(attempt_id, 'not_dialled', receipt_for(intent, row['call_id'], 'not_dialled'),
                                  reason, frm=('admitted',))
        return self._view(self.store.get(attempt_id), projection) or never_admitted(str(attempt_id))

    def _call(self, intent: Intent, call_id: str, receipt_for):
        def finish(state, talk=None, reason=''):
            self.store.finish(intent.attempt_id, state, receipt_for(intent, call_id, state, talk), reason,
                              owner=self.owner, frm=('in_call',) if talk is not None else ('dialling', 'in_call'))

        if self.clock() >= intent.not_after:  # claim and dial are adjacent; re-check anyway
            return finish('not_dialled', reason='not_after_passed')
        spec = {'call_id': call_id, 'request_id': intent.request_id, 'attempt_id': intent.attempt_id,
                'account_ref': intent.account_ref, 'target_ref': intent.target_ref, 'not_after': intent.not_after}
        try:
            result = self.adapter.originate(spec)
        except Exception:
            return finish('unknown', reason='originate_failed')
        outcome = result.get('outcome') if isinstance(result, dict) else None
        if outcome in {'no_answer', 'refused'}:
            return finish(outcome, reason='provider_' + outcome)
        if outcome != 'answered' or result.get('handle') is None:
            return finish('unknown', reason='unrecognised_provider_result')
        handle = result['handle']
        try:
            if not self.store.move(intent.attempt_id, self.owner, 'dialling', 'in_call'):
                # The original handle must still close, but a lost durable
                # claim may not start a dialogue or publish a terminal answer.
                return
            talk = converse(intent, handle)
        except Exception:
            return finish('unknown', reason='conversation_failed')
        finally:
            try:
                handle.hangup()
            except Exception:
                pass
        return finish(talk.outcome, talk, '' if talk.outcome == 'confirmed' else 'dialogue_' + talk.outcome)


def converse(intent: Intent, handle) -> Talk:
    """Drive the pure dialogue over the call handle; bounded."""
    evaluator = configured_read_evaluator()
    # Explicit Python rollback only (REMOVE_AFTER 2027-03-07). The selected
    # native transition owns the spoken dialogue; gateway effects stay here.
    talk = opening(intent) if evaluator is None else selected_dialogue(intent, None, None, evaluator)
    for _ in range(MAX_EVENTS):
        for prompt in talk.prompts:
            handle.say(prompt)
        if talk.phase == 'done':
            return talk
        event = handle.listen()
        talk = step(intent, talk, event) if evaluator is None else selected_dialogue(intent, talk, event, evaluator)
    return Talk(phase='done', outcome='no_answer')


# HTTP glue (called from http_api.py).

PATH = '/v1/calls/phone/noticeplace/question-v1'
PATHS = frozenset({PATH, PATH + '/readback', PATH + '/readiness'})


def machine_token(env=os.environ) -> str:
    return str(env.get('USERIO_QUESTION_PHONE_TOKEN', ''))


def route_for(service, env=os.environ) -> QuestionCallRoute:
    config = config_from_env(env)
    database = env.get('USERIO_QUESTION_PHONE_DB') or str(
        Path(env.get('USERIO_STATE_DIR', '.')) / 'question-phone-calls.sqlite3')
    adapter = getattr(service, '_question_phone_adapter', None)
    with service._manual_send_lock:
        cached = getattr(service, '_question_phone_route', None)
        if cached is None or cached.store.path != database or cached.adapter is not adapter:
            cached = service._question_phone_route = QuestionCallRoute(database, adapter, config)
        cached.config = config
    return cached


def handle_http(service, path, payload, env=os.environ):
    """Return (status, body). Admission queues the attempt; a worker dials it."""
    route = route_for(service, env)
    if path.endswith('/readiness'):
        return 200, route.readiness()
    if path.endswith('/readback'):
        attempt_id = payload.get('attempt_id') if isinstance(payload, dict) else None
        if not isinstance(attempt_id, str) or not attempt_id:
            return 400, {'error': 'attempt_id required'}
        return 200, route.readback(attempt_id)
    try:
        admitted = route.admit(payload)
    except Conflict:
        return 409, {'error': 'question_request_conflict'}
    except Refused as error:
        code = 'question_phone_disabled' if str(error) == 'question_phone_disabled' else 'question_admission_refused'
        return 403, {'error': code}
    except PermissionError:
        return 403, {'error': 'question_binding_mismatch'}
    threading.Thread(target=route.drain, name='question-phone-dial', daemon=True).start()
    return 200, admitted
