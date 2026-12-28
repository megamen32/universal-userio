"""A durable stop request is not a provider terminal receipt."""
import threading
import uuid

import pytest

from universal_userio.dion_calls import DionCalls
from universal_userio.telegram_calls import TelegramCalls


@pytest.mark.parametrize('manager_cls,owner_key', [
    (DionCalls, 'user_id'), (TelegramCalls, 'owner_user_id'),
])
def test_stop_request_survives_worker_snapshot(tmp_path, manager_cls, owner_key):
    manager = manager_cls(None, root=tmp_path)
    identity = str(uuid.uuid4())
    record = {'call_id': identity, owner_key: 'owner', 'status': 'active'}
    manager._save(record)
    event = threading.Event()
    manager.active[identity] = {'stop': event} if manager_cls is DionCalls else event
    with pytest.raises(KeyError):
        manager.stop(identity, 'another')
    assert not event.is_set()
    receipt = manager.stop(identity, 'owner')
    assert event.is_set()
    assert receipt['stop_requested'] is True
    assert receipt['status'] == 'active'
    assert manager.get(identity, 'owner')['stop_requested'] is True
    manager._save(dict(record, status='unknown'))
    manager.active.pop(identity)
    assert manager.get(identity, 'owner')['stop_requested'] is True
    assert manager.get(identity, 'owner')['status'] == 'unknown'
    assert manager.stop(identity, 'owner')['stop_requested'] is True
