"""Reject versioned route/actor drift before any call manager or provider access."""
import json
from unittest.mock import Mock

import pytest
from universal_userio import matrix_calls, noticeplace_calls, telegram_calls
from test_matrix_request_closure import setup as matrix_setup, DEST as MATRIX_DEST, FENCED_PAYLOAD
from test_telegram_fenced_generation import setup as telegram_setup, DEST as TELEGRAM_DEST, PAYLOAD, OWNER


@pytest.mark.parametrize('channel,mutation', [
    ('matrix','actor'), ('matrix','account'), ('matrix','target'), ('matrix','room'),
    ('telegram','actor'), ('telegram','account'), ('telegram','target'),
    ('matrix','missing'), ('telegram','missing'), ('matrix','extra'), ('telegram','extra'),
    ('matrix','malformed'), ('telegram','malformed'),
])
def test_binding_drift_is_denied_before_manager_and_claim(
        matrix_setup, telegram_setup, monkeypatch, channel, mutation):
    if channel=='matrix':
        service, root, _, _, _, _, worker = matrix_setup
        actor, destination, base, module = 'owner', MATRIX_DEST, FENCED_PAYLOAD, matrix_calls
    else:
        service, root, _, provider, worker, _, _ = telegram_setup
        actor, destination, base, module = OWNER, TELEGRAM_DEST, PAYLOAD, telegram_calls
    payload=dict(base,expected_binding=dict(actor_id=actor,**destination))
    manager=Mock(side_effect=AssertionError('call manager must not be accessed'))
    monkeypatch.setattr(module,'calls_for',manager)
    if mutation=='actor':
        actor='changed-fixture-actor'
    elif mutation in {'account','target','room'}:
        value={'account':'matrix:changed' if channel=='matrix' else 'telegram:100003',
               'target':'@changed:invalid' if channel=='matrix' else '100003',
               'room':'!changed:invalid'}[mutation]
        monkeypatch.setenv(f'USERIO_{channel.upper()}_NOTICE_{mutation.upper()}',value)
    elif mutation=='missing':
        payload.pop('expected_binding')
    elif mutation=='malformed':
        payload['expected_binding']['actor_id']=True
    else:
        payload['expected_binding']['extra']='untrusted'
    for method in (noticeplace_calls.noticeplace_fenced_call, noticeplace_calls.noticeplace_close):
        with pytest.raises(PermissionError, match='binding'):
            method(service,actor,payload,channel=channel)
    manager.assert_not_called()
    worker.assert_not_called()
    assert not any(p.is_dir() for p in root.iterdir())
    if channel=='telegram': provider._capabilities.assert_not_called()


def test_scoped_matrix_keeps_recipient_and_authenticated_actor_pin(
        matrix_setup,tmp_path,monkeypatch):
    service,root,_,_,_,_,worker=matrix_setup
    destination=dict(MATRIX_DEST,participants=['@a:invalid','@b:invalid'])
    route=tmp_path/'binding-routes.json'
    route.write_text(json.dumps({'routes':[dict(destination,user_id='qa-owner')]}))
    route.chmod(0o600)
    monkeypatch.setenv('USERIO_MATRIX_NOTICE_ROUTES_FILE',str(route))
    payload=dict(FENCED_PAYLOAD,destination=destination,
                 expected_binding=dict(actor_id='owner',**MATRIX_DEST))
    manager=Mock(side_effect=AssertionError('call manager must not be accessed'))
    monkeypatch.setattr(matrix_calls,'calls_for',manager)
    for method in (noticeplace_calls.noticeplace_fenced_call, noticeplace_calls.noticeplace_close):
        with pytest.raises(PermissionError,match='binding'):
            method(service,'changed-fixture-actor',payload,machine_authorized=True)
    manager.assert_not_called()
    worker.assert_not_called()
    assert not any(p.is_dir() for p in root.iterdir())
