"""Actual registered passive read cannot return/import one native identity twice."""
import pytest

from universal_userio.connector_contract import ConnectorRegistry
from universal_userio.contracts import InboxMessage
from universal_userio.messenger import Messenger
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

ACCOUNT, PEER = 'telegram:123', '4242'
SEED = ACCOUNT + '|' + PEER + ':100'


class Connector:
    def __init__(self, rows):
        self.rows = rows
        self.calls = []
        self.poll = None

    def capabilities(self):
        return ['history.refresh']

    def execute(self, request):
        self.calls.append(request)
        items = []
        for mid, native, text in self.rows:
            items.append({'source': {'account_ref': ACCOUNT, 'conversation_id': request['input']['conversation_id'],
                            'peer_id': PEER, 'channel': 'telegram', 'message_id': mid,
                            'provider_message_id': native, 'direction': 'incoming'},
                          'author': {'id': PEER}, 'text': text, 'at': 1700000001,
                          'edited_at': 0, 'media': []})
            if self.poll is not None:
                items[-1]['poll'] = self.poll
        return {'version':1,'request_id':request['request_id'],'ok':True,
                'result': {'messages':items,'next_cursor':'','partial':True,'more_stored':False,'page_limit':2}}


def world(tmp_path, monkeypatch, rows, *, evaluator=None):
    import sys
    from types import SimpleNamespace
    monkeypatch.setenv('USERIO_CORE_READ_VALIDATION', 'rust' if evaluator else 'python')
    monkeypatch.setenv('USERIO_CONNECTORS_V1', '[]')
    if evaluator:
        monkeypatch.setitem(sys.modules, '_userio_core', SimpleNamespace(evaluate=evaluator))
    store = SQLiteUserIOStore(tmp_path/'state.sqlite')
    store.register_account(account_id=ACCOUNT, provider='telegram', display_name='Fixture',
                           can_read=True, can_reply=False, credential_ref='fixture')
    service = UserIOService(store, None, None)
    chat, _ = service.receive(InboxMessage('telegram', SEED, PEER, 'seed', 1,
                                           peer_id=PEER, conversation_kind='direct'),
                              route_id='telegram', account_ref=ACCOUNT)
    connector = Connector(rows)
    service.connector_registry = ConnectorRegistry({(store.owner().user_id, ACCOUNT): [connector]})
    return store, Messenger(store, service, store.owner()), chat, connector


ALIASES = [(ACCOUNT+'|'+PEER+':77','77','first text'), (PEER+':77','77','conflicting text')]


@pytest.mark.parametrize('rows', [ALIASES, list(reversed(ALIASES)), [ALIASES[0],ALIASES[0]]])
def test_native_identity_duplicate_rejects_whole_registered_page(tmp_path, monkeypatch, rows):
    store, api, chat, connector = world(tmp_path, monkeypatch, rows)
    try:
        with pytest.raises(ValueError, match='invalid_provider_history'):
            api.history(ACCOUNT, chat, limit=2, refresh=True)
        assert len(connector.calls) == 1
        assert [row[0] for row in store._connection.execute('SELECT message_id FROM messages')] == [SEED]
    finally:
        store.close()


def test_distinct_native_ids_keep_legacy_and_scoped_coordinates(tmp_path, monkeypatch):
    store, api, chat, connector = world(tmp_path, monkeypatch,
        [(PEER+':76','76','legacy'),(ACCOUNT+'|'+PEER+':77','77','scoped')])
    try:
        page = api.history(ACCOUNT, chat, limit=2, refresh=True)
        assert page['fresh'] and page['provider_read_acknowledged'] is False
        assert [row['source']['provider_message_id'] for row in page['messages']] == ['76','77']
        assert len(connector.calls) == 1
        assert {row[0] for row in store._connection.execute('SELECT message_id FROM messages')} == {SEED,PEER+':76',ACCOUNT+'|'+PEER+':77'}
    finally:
        store.close()


@pytest.mark.parametrize('selected', [False, True], ids=['python-rollback', 'selected-core'])
def test_legacy_telegram_poll_snapshot_matches_fresh_cached_and_reopened_history(tmp_path, monkeypatch, selected):
    legacy_id = PEER + ':8'
    connector_id = ACCOUNT + '|' + legacy_id
    store, api, chat, connector = world(
        tmp_path, monkeypatch, [(connector_id, '8', 'poll')])
    poll = {'question': 'Which season?', 'options': [
        {'text': 'Spring', 'votes': 0}, {'text': 'Autumn', 'votes': None}], 'total_voters': None}
    connector.poll = poll
    seen_at = 1700000010
    from types import SimpleNamespace
    from universal_userio import connector_live_history, rust_core_binding
    monkeypatch.setattr(connector_live_history, 'time', SimpleNamespace(time=lambda: seen_at))
    projected_ids = []
    if selected:
        import json
        def evaluate(raw):
            request = json.loads(raw)
            operation, value = request['operation'], request['input']
            if operation == 'history.project_poll_observation':
                assert value['scope']['account_ref'] == ACCOUNT
                assert value['scope']['conversation_id'] == chat
                assert value['scope']['provider_message_id'] == '8'
                assert value['scope']['message_id'] == value['item']['source']['message_id']
                projected_ids.append(value['scope']['message_id'])
                result = {'poll': value['item']['poll']}
            else:
                assert operation in {'history.validate_refresh_header_shape',
                                     'history.validate_refresh_identities',
                                     'history.validate_refresh_item_shape'}
                result = {'valid': True}
            return json.dumps({'version': 1, 'request_id': request['request_id'],
                               'ok': True, 'result': result}).encode()
        # Isolate the existing pure ABI only, keeping actual admission,
        # passive ingest, stored legacy coordinate and transaction.
        monkeypatch.setattr(connector_live_history, 'store_read_evaluator', lambda _: evaluate)
        monkeypatch.setattr(rust_core_binding, 'store_read_evaluator', lambda _: evaluate)

    def check_snapshot(page, message_id, mode):
        assert page['mode'] == mode
        message, = page['messages']
        assert message['source']['message_id'] == message_id
        assert message['poll'] == poll
        assert message['poll_observed_at'] == seen_at

    try:
        # Seed the row as old ingestion stored it, bypassing the canonical ID
        # normalization at the current service receive boundary.
        legacy = InboxMessage('telegram', legacy_id, PEER, 'old poll', 1700000001, peer_id=PEER)
        policy = store.policy_for(legacy, fallback_route_id='telegram', user_id=store.owner().user_id)
        assert store.ingest(legacy, conversation_id=chat, policy=policy, account_ref=ACCOUNT, passive=True)
        assert store.message(legacy_id, source='telegram')['conversation_id'] == chat
        fresh = api.history(ACCOUNT, chat, limit=2, refresh=True)
        cached = api.history(ACCOUNT, chat, limit=1)
        assert not store.message(connector_id, source='telegram')
        check_snapshot(cached, legacy_id, 'stored')
        check_snapshot(fresh, connector_id, 'provider')
        if selected:
            assert connector_id in projected_ids and legacy_id in projected_ids

        other_account = 'telegram:456'
        store.register_account(account_id=other_account, provider='telegram', display_name='Other fixture',
                               can_read=True, can_reply=False, credential_ref='fixture')
        for refresh in (True, False):
            with pytest.raises(KeyError, match='conversation_not_found'):
                api.history(other_account, chat, refresh=refresh)
        assert len(connector.calls) == 1
    finally:
        store.close()

    reopened = SQLiteUserIOStore(tmp_path/'state.sqlite')
    try:
        stored_api = Messenger(reopened, UserIOService(reopened, None, None), reopened.owner())
        check_snapshot(stored_api.history(ACCOUNT, chat, limit=1), legacy_id, 'stored')
    finally:
        reopened.close()


def fixture_rows():
    import json
    from pathlib import Path
    return json.loads((Path(__file__).resolve().parents[1] /
                       'rust/userio-core/tests/fixtures/live_history_identities_v1.json').read_text())


@pytest.mark.parametrize('row', fixture_rows(), ids=lambda row: row['id'])
def test_history_identity_reference_fixture(row):
    from universal_userio.connector_live_history import unique_live_history_ids
    assert unique_live_history_ids(row['identities']) is row['valid']


@pytest.mark.parametrize('failure', ['duplicate', 'wrong-id', 'malformed', 'exception'])
def test_selected_history_identity_rejects_page_without_fallback(tmp_path, monkeypatch, failure):
    import json
    from universal_userio.connector_live_history import unique_live_history_ids
    rows = ALIASES if failure == 'duplicate' else [(PEER+':76','76','legacy'),(ACCOUNT+'|'+PEER+':77','77','scoped')]
    seen = []
    seed_calls = []
    def evaluate(raw):
        request = json.loads(raw)
        if request['operation'] == 'peer.conversation_key':
            assert request['input'] == {'source':'telegram','account_ref':ACCOUNT,'peer_id':PEER,
                'sender':PEER,'sender_folded':PEER,'telegram_numeric_peer':True,'native_sms':False}
            seed_calls.append(request['input'])
            return json.dumps({'version':1,'request_id':request['request_id'],'ok':True,
                'result':{'conversation_key':f'telegram:{ACCOUNT}:{PEER}'}}).encode()
        if request['operation'] == 'history.validate_refresh_header_shape':
            assert request['input'] == {'limit': 2, 'message_count': 2, 'cursor_chars': 0,
                'partial': True, 'more_stored': False, 'page_limit': 2}
            return json.dumps({'version':1,'request_id':request['request_id'],'ok':True,
                'result':{'valid':True}}).encode()
        assert request['operation'] == 'history.validate_refresh_identities'
        seen.append(request['input'])
        result = {'valid':unique_live_history_ids(request['input']['identities'])}
        if failure == 'exception':
            raise RuntimeError('synthetic binding failure')
        if failure == 'wrong-id':
            request['request_id'] = 'foreign'
        if failure == 'malformed':
            result = {'valid':1}
        return json.dumps({'version':1,'request_id':request['request_id'],'ok':True,'result':result}).encode()
    store, api, chat, connector = world(tmp_path, monkeypatch, rows, evaluator=evaluate)
    try:
        assert len(seed_calls) == 1
        with pytest.raises(ValueError, match='invalid_provider_history'):
            api.history(ACCOUNT, chat, limit=2, refresh=True)
        assert seen == [{'identities':[[mid,pid] for mid,pid,_ in rows]}]
        assert len(connector.calls) == 1
        assert [row[0] for row in store._connection.execute('SELECT message_id FROM messages')] == [SEED]
    finally:
        store.close()
