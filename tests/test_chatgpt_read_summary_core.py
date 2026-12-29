"""Existing CDP and Web list adapters must expose typed opaque read IDs."""
import pytest

from universal_userio import adapters
from universal_userio.adapters import ChatGPTCDPChannelAdapter, ChatGPTWebChannelAdapter
from universal_userio.store import SQLiteUserIOStore


class Cdp:
    def __init__(self, rows):
        self.rows = rows
        self.calls = []

    def call(self, name, arguments):
        assert name == 'list_chats'
        self.calls.append(arguments)
        return {'chats': self.rows}


def web_fixture(store, monkeypatch, rows):
    calls = []
    cache = {}
    monkeypatch.setattr(adapters, '_chatgpt_require_configured', lambda username: None)
    monkeypatch.setattr(adapters, '_chatgpt_accounts', lambda username: {'fixture-account': []})
    def request(username, slug, url):
        assert slug == 'fixture-account' and '/conversations?' in url
        calls.append(url)
        return {'items': rows}
    monkeypatch.setattr(adapters, '_chatgpt_request', request)
    monkeypatch.setattr(adapters, '_chatgpt_chat_accounts', cache)
    return ChatGPTWebChannelAdapter(store, None, store.owner().user_id), calls, cache


@pytest.mark.parametrize('identifier', [None, '', 123, {'id':'foreign'}, ['foreign'], True])
def test_web_and_cdp_reject_malformed_list_identity(tmp_path, monkeypatch, identifier):
    store = SQLiteUserIOStore(tmp_path/'state.sqlite')
    try:
        cdp = Cdp([{'chatRef': identifier, 'title':'Fixture'}])
        cdp_adapter = ChatGPTCDPChannelAdapter(store,None,store.owner().user_id,client=cdp)
        with pytest.raises(RuntimeError, match='chatRef'):
            cdp_adapter.list()
        assert len(cdp.calls) == 1
        web, calls, cache = web_fixture(store,monkeypatch,[{'id':identifier,'title':'Fixture'}])
        with pytest.raises(RuntimeError, match='chat identity'):
            web.list()
        assert len(calls) == 1 and cache == {}
    finally:
        store.close()


def test_valid_read_summaries_preserve_adapter_specific_shape(tmp_path, monkeypatch):
    store = SQLiteUserIOStore(tmp_path/'state.sqlite')
    try:
        cdp = Cdp([{'chatRef':'opaque_ref','title':'Fixture','preview':'😀'*501,'unread':True}])
        cdp_adapter = ChatGPTCDPChannelAdapter(store,None,store.owner().user_id,client=cdp)
        assert cdp_adapter.list() == [{'id':'opaque_ref','channel':'chatgpt','title':'Fixture',
                                      'last_message_snippet':'😀'*500,'unread':True}]
        web, calls, cache = web_fixture(store,monkeypatch,[{'id':'chat-1','title':'Fixture'}])
        rows = web.list(limit=3)
        assert rows == [{'id':'chat-1','channel':'chatgpt','title':'Fixture','last_message_snippet':'',
                         'unread':0,'account':'fixture-account'}]
        assert type(rows[0]['unread']) is int
        assert len(calls) == 1 and cache == {(store.owner().username,'chat-1'):'fixture-account'}
    finally:
        store.close()


def fixture_rows():
    import json
    from pathlib import Path
    return json.loads((Path(__file__).resolve().parents[1] /
                       'rust/userio-core/tests/fixtures/chat_list_summary_v1.json').read_text())


def summarize(payload, *, evaluator=None):
    return adapters._read_chat_summary(payload['id'],payload['channel'],payload['title'],payload['preview'],
                                        payload['unread'],error='fixture invalid',evaluator=evaluator)


@pytest.mark.parametrize('row', fixture_rows(), ids=lambda row: row['id'])
def test_read_summary_reference_fixture(row):
    if row['result']['valid']:
        assert summarize(row['input']) == row['result']['summary']
    else:
        with pytest.raises(RuntimeError,match='fixture invalid'):
            summarize(row['input'])


@pytest.mark.parametrize('failure', ['exception','foreign-id','wrong-unread-type','wrong-preview','wrong-request'])
def test_selected_web_summary_refuses_failure_without_cache_or_fallback(tmp_path,monkeypatch,failure):
    import json
    store = SQLiteUserIOStore(tmp_path/'state.sqlite')
    seen = []
    def evaluate(raw):
        request = json.loads(raw)
        seen.append(request)
        summary = summarize(request['input'])
        if failure == 'exception':
            raise RuntimeError('synthetic failure')
        if failure == 'foreign-id':
            summary['id'] = 'foreign'
        if failure == 'wrong-unread-type':
            summary['unread'] = False
        if failure == 'wrong-preview':
            summary['last_message_snippet'] = 'invented'
        if failure == 'wrong-request':
            request['request_id'] = 'foreign'
        return json.dumps({'version':1,'request_id':request['request_id'],'ok':True,
                           'result':{'valid':True,'summary':summary}}).encode()
    store._core_read_evaluator = evaluate
    try:
        web,calls,cache = web_fixture(store,monkeypatch,[{'id':'chat-1','title':'Fixture'}])
        with pytest.raises(RuntimeError,match='chat identity'):
            web.list()
        assert len(calls) == len(seen) == 1 and cache == {}
        assert seen[0]['operation'] == 'read.project_chat_summary'
    finally:
        store.close()
