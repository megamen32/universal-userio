"""Malformed connector read errors are typed unknown, not Python exceptions."""
import pytest

from universal_userio.connector_contract import ConnectorError, ConnectorRegistry
from universal_userio.contracts import InboxMessage
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


class Connector:
    def __init__(self, error):
        self.error = error
        self.calls = []

    def capabilities(self):
        return ['channels.read', 'history', 'history.refresh']

    def execute(self, request):
        self.calls.append(request)
        return {'version':1, 'request_id':request['request_id'], 'ok':False, 'error':self.error}


@pytest.mark.parametrize('operation', ['channels.read', 'history', 'history.refresh'])
@pytest.mark.parametrize('error', [{'code':['not_found'], 'effect':'none'},
                                  {'code':{'code':'forbidden'}, 'effect':'none'}])
def test_malformed_dispatched_read_error_is_unknown(operation, error):
    connector = Connector(error)
    registry = ConnectorRegistry({('user','account'):[connector]})
    with pytest.raises(ConnectorError, match='^unknown$') as failure:
        registry.execute('user','account',operation,{'conversation_id':'fixture','limit':1})
    assert failure.value.effect == 'unknown' and len(connector.calls) == 1


def test_real_mcp_registered_read_reports_documented_error(tmp_path, monkeypatch):
    monkeypatch.setenv('USERIO_CORE_READ_VALIDATION','python')
    monkeypatch.setenv('USERIO_CONNECTORS_V1','[]')
    store = SQLiteUserIOStore(tmp_path/'state.sqlite')
    try:
        service = UserIOService(store, None, None)
        account = 'synthetic-account'
        store.register_account(account_id=account, provider='unseen', display_name='Synthetic',
                               can_read=True, can_reply=False, credential_ref='synthetic')
        chat,_ = service.receive(InboxMessage('unseen','msg','Fixture','seed',1),route_id='unseen')
        store.set_conversation_account(chat, account)
        connector = Connector({'code':['not_found'],'effect':'none'})
        service.connector_registry = ConnectorRegistry({(store.owner().user_id,account):[connector]})
        api = UserIOMcpSurface(store,service)
        bad = api.dispatch('userio.channels.read',{'chat_id':chat})
        assert bad.get('error') == 'unknown', bad
        connector.error = {'code':'not_found','effect':'none'}
        valid = api.dispatch('userio.channels.read',{'chat_id':chat})
        assert valid.get('error') == 'not_found', valid
        assert len(connector.calls) == 2
    finally:
        store.close()


@pytest.mark.parametrize('code,effect,expected', [
    ('unsupported_operation','none',('unsupported_operation','none')),
    ('invalid_request','none',('invalid_request','none')),
    ('forbidden','none',('forbidden','none')),
    ('not_found','none',('not_found','none')),
    ('unavailable','none',('unavailable','unknown')),
    ('unknown','none',('unknown','unknown')),
    ('private-error','none',('unknown','unknown')),
    ('forbidden',{'none':True},('forbidden','unknown')),
])
def test_existing_declared_read_classification_is_preserved(code,effect,expected):
    connector = Connector({'code':code,'effect':effect})
    registry = ConnectorRegistry({('user','account'):[connector]})
    with pytest.raises(ConnectorError) as error:
        registry.read('user','account',{'chat_id':'fixture'})
    assert (str(error.value),error.value.effect) == expected


def fixture_rows():
    import json
    from pathlib import Path
    return json.loads((Path(__file__).resolve().parents[1] /
                       'rust/userio-core/tests/fixtures/read_error_v1.json').read_text())


@pytest.mark.parametrize('row', fixture_rows(), ids=lambda row: row['id'])
def test_reference_error_fixture_through_actual_registry(row):
    connector = Connector(row['input'])
    registry = ConnectorRegistry({('user','account'):[connector]})
    with pytest.raises(ConnectorError) as error:
        registry.read('user','account',{'chat_id':'fixture'})
    assert {'code':str(error.value),'effect':error.value.effect} == row['expected']
    assert len(connector.calls) == 1


@pytest.mark.parametrize('failure', ['exception','wrong-id','malformed','invented-code','invented-effect'])
def test_selected_error_classification_has_no_fallback_or_invented_result(failure):
    import json
    seen = []
    connector = Connector({'code': ['forbidden'] if failure == 'invented-code' else 'forbidden',
                          'effect': None if failure == 'invented-effect' else 'none'})
    def evaluate(raw):
        request = json.loads(raw)
        if request["operation"] == "connector.normalize_capabilities":
            # A linked selected-core registry projects discovery before the
            # dispatched read; fault injection belongs only to the read error.
            return json.dumps({"version":1,"request_id":request["request_id"],"ok":True,
                               "result":{"valid":True,"capabilities":sorted(set(request["input"]["capabilities"]))}}).encode()
        assert request["operation"] == "read.normalize_error"
        seen.append(request)
        if failure == 'exception':
            raise RuntimeError('synthetic failure')
        result = {'code':'forbidden','effect':'none'}
        if failure == 'wrong-id':
            request['request_id'] = 'foreign'
        if failure == 'malformed':
            result = {'code':'forbidden','effect':['none']}
        return json.dumps({'version':1,'request_id':request['request_id'],'ok':True,'result':result}).encode()
    registry = ConnectorRegistry({('user','account'):[connector]},read_evaluator=evaluate)
    with pytest.raises(ConnectorError,match='^unknown$') as error:
        registry.read('user','account',{'chat_id':'fixture'})
    assert error.value.effect == 'unknown' and len(connector.calls) == len(seen) == 1
    assert seen[0]['operation'] == 'read.normalize_error'
    assert seen[0]['input'] == {'code':None if failure=='invented-code' else 'forbidden',
                                'effect':None if failure=='invented-effect' else 'none'}
