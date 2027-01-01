"""Synthetic relay capability + real UserIO Notice Place admission; no dial."""
import io
import json
import socket
from unittest.mock import Mock

import pytest

from universal_userio import noticeplace_calls, runtime, telegram_calls

ACCOUNT = 'telegram:100001'
TARGET = '100002'
CAPS = dict(configured=True, account_id=ACCOUNT, recipient_id=TARGET, methods=[
    'messages.getDhConfig', 'phone.requestCall', 'phone.confirmCall',
    'phone.sendSignalingData', 'phone.discardCall',
])


@pytest.fixture
def route(tmp_path, monkeypatch):
    monkeypatch.setattr(runtime, 'FastAgentDraftGenerator', Mock())
    token_file = tmp_path / 'fixture.token'
    token_file.write_text('fixture-only')
    token_file.chmod(0o600)
    control = tmp_path / 'voice.sock'
    with socket.socket(socket.AF_UNIX) as voice_socket:
        voice_socket.bind(str(control))
        env = {
            'USERIO_DB_PATH': str(tmp_path / 'userio.sqlite3'),
            'USERIO_AI_ENDPOINT': 'http://127.0.0.1:4000/v1',
            'USERIO_AI_TOKEN': 'synthetic',
            'USERIO_AI_MODEL': 'synthetic',
            'USERIO_TELEGRAM_NOTICE_ACCOUNT': ACCOUNT,
            'USERIO_TELEGRAM_NOTICE_TARGET': TARGET,
            'USERIO_TELEGRAM_CALL_RELAY_URL': 'http://127.0.0.1:1',
            'USERIO_TELEGRAM_CALL_RELAY_TOKEN_FILE': str(token_file),
            'USERIO_TELEGRAM_CALL_CONTROL_SOCKET': str(control),
        }
        for key in ('USERIO_TELEGRAM_NOTICE_ACCOUNT', 'USERIO_TELEGRAM_NOTICE_TARGET'):
            monkeypatch.setenv(key, env[key])
        yield env


def configure(route, tmp_path, monkeypatch, capabilities, request):
    service = runtime.build_service(route)
    store = service._store
    owner = store.default_user_id
    assert service.telegram_call_relays[ACCOUNT].authorized_user == owner
    store.register_account(account_id=ACCOUNT, provider='telegram', display_name='Fixture',
                           can_read=True, can_reply=True, credential_ref='telegram-qr:fixture',
                           user_id=owner)
    request.addfinalizer(store.close)
    manager = telegram_calls.TelegramCalls(service, tmp_path / 'claims')
    monkeypatch.setattr(telegram_calls, 'calls_for', lambda _: manager)
    thread = Mock()
    monkeypatch.setattr(telegram_calls.threading, 'Thread', thread)
    seen = []

    def opener(request, *, timeout):
        seen.append((request.get_method(), request.full_url, request.data))
        return io.BytesIO(json.dumps(capabilities).encode())

    service.telegram_call_relays[ACCOUNT].opener = opener
    return service, manager, thread, seen


def test_noticeplace_admits_once_without_creating_a_second_session(route, tmp_path, monkeypatch, request):
    service, manager, thread, seen = configure(route, tmp_path, monkeypatch, CAPS, request)
    assert ACCOUNT not in service.messenger_providers

    def complete_fixture_call(*, target, args, **kwargs):
        record, provider, _ = args
        assert target == manager._run
        assert provider.control_socket == route['USERIO_TELEGRAM_CALL_CONTROL_SOCKET']
        record['status'] = 'unanswered'
        manager._save(record)
        manager.active.pop(record['call_id'])
        return Mock()

    thread.side_effect = complete_fixture_call
    payload = dict(incident_id='synthetic-incident', title='Synthetic', delivery_key='synthetic-delivery')
    result = noticeplace_calls.noticeplace_call(service, service._store.default_user_id, payload, channel='telegram')
    assert result['status'] == 'unanswered'
    assert manager.get(result['call_id'], service._store.default_user_id)['status'] == 'unanswered'
    assert noticeplace_calls.noticeplace_call(service, service._store.default_user_id, payload, channel='telegram') == result
    assert thread.call_count == 1
    assert seen == [('GET', 'http://127.0.0.1:1/userio/telegram/calls/capabilities', None)]


@pytest.mark.parametrize('bad', [
    {'recipient_id': '100003'}, {'account_id': 'telegram:100003'},
    {'configured': False}, {'methods': []},
])
def test_bad_capabilities_never_claim_or_dispatch(route, tmp_path, monkeypatch, bad, request):
    service, manager, thread, seen = configure(route, tmp_path, monkeypatch, dict(CAPS, **bad), request)
    with pytest.raises(PermissionError, match='not ready'):
        noticeplace_calls.noticeplace_call(
            service, service._store.default_user_id, dict(incident_id='synthetic-incident', title='Synthetic'), channel='telegram')
    assert not manager.root.exists()
    assert len(seen) == 1 and seen[0][0] == 'GET'
    thread.assert_not_called()


def test_unmounted_control_socket_does_not_contact_relay(route, tmp_path, monkeypatch, request):
    route['USERIO_TELEGRAM_CALL_CONTROL_SOCKET'] = str(tmp_path / 'missing.sock')
    _, manager, thread, seen = configure(route, tmp_path, monkeypatch, CAPS, request)
    with pytest.raises(PermissionError, match='control socket unavailable'):
        manager.start(user_id=manager.service._store.default_user_id, account_ref=ACCOUNT, target=TARGET, purpose='Synthetic',
                      request_id='synthetic-request-id', confirm=True)
    assert not manager.root.exists()
    assert seen == []
    thread.assert_not_called()


def test_unset_call_relay_leaves_existing_telegram_outbox_alone(route):
    del route['USERIO_TELEGRAM_CALL_RELAY_URL']
    del route['USERIO_TELEGRAM_CALL_RELAY_TOKEN_FILE']
    route['USERIO_TELEGRAM_QR_URL'] = 'http://127.0.0.1:2'
    service = runtime.build_service(route)
    try:
        assert service.telegram_call_relays == {}
        assert service.telegram_outbox._base_url == 'http://127.0.0.1:2'
    finally:
        service._store.close()
