"""Synthetic transport loss without a meeting or external provider."""
import uuid

import pytest

from universal_userio.telemost.meetings import Meetings
from universal_userio.telemost.worker import Worker


ARGS = dict(user_id='test-user', url='https://telemost.yandex.ru/j/12345678901234',
            request_id='test-request-0001', max_seconds=120)
ID = str(uuid.uuid5(uuid.NAMESPACE_URL, 'userio:telemost:test-user:test-request-0001'))


@pytest.mark.parametrize('lost_before_effect', [True, False])
def test_start_reconciles_exact_remote_receipt(tmp_path, monkeypatch, lost_before_effect):
    meetings = Meetings(None, tmp_path)
    monkeypatch.setattr(meetings, '_command', lambda: [])
    monkeypatch.setattr('universal_userio.telemost.meetings.threading.Thread',
                        lambda **kw: type('Thread', (), {'start': lambda self: None})())
    calls = []
    saved = {}
    def remote(payload):
        calls.append(payload['op'])
        assert payload.get('id') == ID and payload['owner'] == ARGS['user_id']
        if payload['op'] == 'start':
            if len(calls) == 1 and lost_before_effect:
                raise RuntimeError('lost before effect')
            saved.update(payload, status='accepted')
            if len(calls) == 1:
                raise RuntimeError('lost after effect')
            return saved.copy()
        if payload['op'] == 'lookup':
            return {'id': ID, 'owner': ARGS['user_id'], 'found': bool(saved),
                    **({'meeting': saved.copy()} if saved else {})}
        assert payload['op'] == 'get'
        return saved.copy()
    monkeypatch.setattr(meetings, '_remote', remote)
    assert meetings.start(**ARGS)['status'] == 'accepted'
    assert meetings.get(ID, ARGS['user_id'])['id'] == ID
    assert calls.count('start') == (2 if lost_before_effect else 1)
    assert 'lookup' in calls


def test_stop_lost_reply_recovers_readback(tmp_path, monkeypatch):
    meetings = Meetings(None, tmp_path)
    record = {'id': ID, 'owner': ARGS['user_id'], 'status': 'recording'}
    meetings._save(record)
    calls = []
    def remote(payload):
        calls.append(payload['op'])
        if payload['op'] == 'stop':
            record['stop_requested'] = True
            raise RuntimeError('response lost')
        assert payload['op'] == 'get'
        return record.copy()
    monkeypatch.setattr(meetings, '_remote', remote)
    assert meetings.stop(ID, ARGS['user_id'])['stop_requested'] is True
    assert calls == ['stop', 'get']


def test_worker_stop_survives_stale_snapshot(tmp_path):
    worker = Worker(tmp_path)
    record = {'id': ID, 'owner': ARGS['user_id'], 'status': 'recording'}
    worker.save(record)
    class Stop:
        def set(self): pass
    worker.active[ID] = (Stop(), None)
    worker.stop(ID, ARGS['user_id'])
    worker.save(record)  # receiver snapshot predates stop
    assert worker.get(ID, ARGS['user_id'])['stop_requested'] is True
    assert worker.lookup(ID, ARGS['user_id'])['meeting']['id'] == ID
    assert worker.lookup(str(uuid.uuid4()), ARGS['user_id'])['found'] is False


def test_legacy_worker_successful_stop_preserves_current_status(tmp_path, monkeypatch):
    meetings = Meetings(None, tmp_path)
    record = {'id': ID, 'owner': ARGS['user_id'], 'status': 'recording'}
    meetings._save(record)
    calls = []
    def remote(payload):
        calls.append(payload['op'])
        return record.copy()
    monkeypatch.setattr(meetings, '_remote', remote)
    # Old GET lacks the new marker; don't fabricate confirmation or retry.
    assert meetings.stop(ID, ARGS['user_id']) == record
    assert calls == ['stop', 'get']
