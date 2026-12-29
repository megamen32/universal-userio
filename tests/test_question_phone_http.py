"""Authenticated HTTP route for owner question calls, fake Asterisk only."""
import json
import threading
import time
from http.server import ThreadingHTTPServer
from urllib.error import HTTPError
from urllib.request import Request, urlopen

import pytest

from test_question_phone_route import CONFIG, FakeAsterisk, YES, payload
from universal_userio.http_api import handler
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

BASE = '/v1/calls/phone/noticeplace/question-v1'


class Generator:
    def suggest(self, *, conversation_id, latest_message):
        return ''


class Outbox:
    pass


@pytest.fixture
def server(tmp_path, monkeypatch):
    for key, value in {'ENABLED': '1', 'ACCOUNT': CONFIG.account_ref, 'TARGET_REF': CONFIG.target_ref,
                       'ACTOR': CONFIG.actor, 'STORE_GENERATION': CONFIG.store_generation,
                       'TOKEN': 'fixture-machine-token', 'ALLOWED_HOURS': '00:00-24:00',
                       'DB': str(tmp_path / 'q.sqlite')}.items():
        monkeypatch.setenv('USERIO_QUESTION_PHONE_' + key, value)
    service = UserIOService(SQLiteUserIOStore(tmp_path / 'userio.sqlite3'), Generator(), Outbox())
    phone = FakeAsterisk(time.time, [{'kind': 'input', 'method': 'dtmf', 'value': '2'}, YES])
    service._question_phone_adapter = phone
    http = ThreadingHTTPServer(('127.0.0.1', 0), handler(service, token='owner-token'))
    threading.Thread(target=http.serve_forever, daemon=True).start()
    yield http, phone
    http.shutdown()


def post(http, path, body, token='fixture-machine-token'):
    request = Request(f'http://127.0.0.1:{http.server_port}{path}', data=json.dumps(body).encode(),
                      headers={'Authorization': 'Bearer ' + token, 'Content-Type': 'application/json'})
    try:
        with urlopen(request, timeout=10) as response:
            return response.status, json.loads(response.read())
    except HTTPError as error:
        return error.code, json.loads(error.read())


def test_machine_admission_dials_once_and_readback_returns_receipt(server):
    http, phone = server
    deadline = time.time() + 600
    status, admitted = post(http, BASE, payload(not_after=deadline))
    assert status == 200 and admitted['ok'] is True and admitted['call_id']
    assert post(http, BASE, payload(not_after=deadline))[1]['call_id'] == admitted['call_id']
    for _ in range(100):
        status, seen = post(http, BASE + '/readback', {'attempt_id': 'att-1'})
        if seen.get('state') == 'confirmed':
            break
        time.sleep(0.05)
    assert seen['receipt']['value'] == 'no' and seen['receipt']['call_id'] == admitted['call_id']
    assert len(phone.originated) == 1
    assert post(http, BASE + '/readiness', {})[1]['ready'] is True


def test_wrong_token_and_conflict_are_refused_without_dial(server):
    http, phone = server
    assert post(http, BASE, payload(not_after=time.time() + 600), token='wrong')[0] == 401
    assert post(http, BASE, payload(not_after=time.time() + 600, expected_binding={
        'actor_id': 'other', 'account_ref': CONFIG.account_ref, 'target_ref': CONFIG.target_ref}))[0] == 403
    assert post(http, BASE + '/readback', {'attempt_id': 'att-1'})[1]['status'] == 'never_admitted'
    assert not phone.originated


def test_route_is_off_by_default(server, monkeypatch):
    http, phone = server
    monkeypatch.delenv('USERIO_QUESTION_PHONE_ENABLED')
    status, body = post(http, BASE, payload(not_after=time.time() + 600))
    assert status == 403 and body['error'] == 'question_phone_disabled'
    assert post(http, BASE + '/readiness', {})[1]['reason'] == \
        'userio_missing_dial_deadline_and_confirmed_answer'
    assert not phone.originated
