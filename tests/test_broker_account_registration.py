import json
import threading
from http.server import ThreadingHTTPServer
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from universal_userio.account_links import inbound, scoped_accounts
from universal_userio.http_api import handler
from universal_userio.personal_tokens import PersonalTokens
from universal_userio.service import UserIOService

from test_account_links import setup  # noqa: F401


def test_registration_is_opt_in_idempotent_and_key_bound(setup, monkeypatch):
    links, one, two, _, _ = setup
    store = links.store
    for principal in (one, two):
        PersonalTokens(store).update_permissions(principal.user_id, principal.token_id, [
            dict(account_ref='telegram:1', access='read_write', chats=None)])
    one, two = (store.authenticate_token_id(p.token_id) for p in (one, two))
    server = ThreadingHTTPServer(('127.0.0.1', 0), handler(UserIOService(store, None, None),
                                                          token='fixture-service'))
    thread = threading.Thread(target=server.serve_forever)
    thread.start()
    base = f'http://127.0.0.1:{server.server_port}'

    def register(secret='fixture-registration', **kwargs):
        data = dict(consumer='product', host_account='opaque', account_ref='telegram:42', active=True)
        request = Request(base + '/v1/broker-accounts', json.dumps(dict(data, **kwargs)).encode(),
                          {'Authorization': f'Bearer {secret}', 'Content-Type': 'application/json'})
        try:
            with urlopen(request, timeout=3) as reply:
                return json.load(reply)
        except HTTPError as err:
            return err.code

    try:
        monkeypatch.delenv('USERIO_BROKER_REGISTRATIONS', raising=False)
        assert register() == 404
        monkeypatch.setenv('USERIO_BROKER_REGISTRATIONS', json.dumps({
            'product': dict(token_id=one.token_id, secret='fixture-registration', connector_url=base),
            'other': dict(token_id=two.token_id, secret='fixture-other', connector_url=base),
        }))
        assert register(secret='fixture-service') == 403
        assert register(consumer='other') == 403
        assert register(account_ref='telegram:1') == 409
        first = register()
        assert first == register()
        assert first['account_ref'] == 'telegram:42'
        assert [a['id'] for a in scoped_accounts(store, one)['accounts']] == ['telegram:1', 'telegram:42']
        assert [a['id'] for a in scoped_accounts(store, two)['accounts']] == ['telegram:1']
        assert len(inbound(store, 'Bearer ' + first['inbound_token'])) == 1
        assert not inbound(store, 'Bearer ' + first['connector_token'])
        assert register(secret='fixture-other', consumer='other') == 409
        assert register(account_ref='telegram:43') == 409
        assert register(active=False) == register(active=False) == {'account_ref': 'telegram:42', 'active': False}
        assert not inbound(store, 'Bearer ' + first['inbound_token'])
        assert [a['id'] for a in scoped_accounts(store, one)['accounts']] == ['telegram:1']
        assert register() == first
        PersonalTokens(store).revoke(one.user_id, one.token_id)
        assert not inbound(store, 'Bearer ' + first['inbound_token'])
        assert register() == 403
    finally:
        server.shutdown()
        thread.join()
        server.server_close()


def test_hidden_chat_scoped_key_cannot_register_broker_account(setup):
    links, one, _, _, _ = setup
    store = links.store
    token = PersonalTokens(store).create(
        one.user_id, 'hidden registration', hidden_chats=['fixture-hidden-chat'])['token']
    server = ThreadingHTTPServer(('127.0.0.1', 0), handler(UserIOService(store, None, None),
                                                          token='fixture-service'))
    thread = threading.Thread(target=server.serve_forever)
    thread.start()
    base = f'http://127.0.0.1:{server.server_port}'
    request = Request(base + '/v1/broker-accounts', b'{}',
                      {'Authorization': f'Bearer {token}', 'Content-Type': 'application/json'})
    try:
        try:
            with urlopen(request, timeout=3):
                raise AssertionError('hidden-chat token unexpectedly reached broker registration')
        except HTTPError as error:
            assert error.code == 403
            assert json.load(error) == {'error': 'connection_read_scope_only'}
    finally:
        server.shutdown()
        thread.join()
        server.server_close()
