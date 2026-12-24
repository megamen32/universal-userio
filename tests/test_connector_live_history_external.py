import pytest
"""Public history refresh through an account-bound loopback connector."""
import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from universal_userio.connector_contract import ConnectorRegistry, HttpConnector
from universal_userio.contracts import InboxMessage
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


def test_public_refresh_imports_two_pages_without_notifications(tmp_path):
    requests = []
    state = {'status':200, 'capabilities':['history.refresh'], 'deny':False}
    class Connector(BaseHTTPRequestHandler):
        def log_message(self, *_): pass
        def respond(self, obj):
            data = json.dumps(obj).encode(); self.send_response(200); self.end_headers(); self.wfile.write(data)
        def do_GET(self):
            if state['status'] != 200:
                self.send_response(state['status']); self.end_headers(); return
            self.respond({'version': 1, 'capabilities': state['capabilities']})
        def do_POST(self):
            request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            requests.append(request)
            if state['deny']:
                self.respond({'version':1,'request_id':request['request_id'],'ok':False,'error':{'code':'forbidden'}}); return
            n = '1' if request['input']['cursor'] else '2'
            projection = {'source': {'account_ref':'max', 'conversation_id':chat, 'peer_id':'0',
                'channel':'max', 'message_id':'max-0-'+n, 'provider_message_id':n,
                'direction':'incoming', 'conversation_kind':'direct', 'thread_id':'',
                'reply_to_provider_message_id':'', 'invocation':{'mention':False,'reply':False}},
                'author':{'id':'88','name':'','username':'','role':'interlocutor'},
                'text':' wire '+n+'\n', 'at':1700000000+int(n), 'edited_at':0, 'media':[]}
            self.respond({'version':1,'request_id':request['request_id'],'ok':True,
                'result':{'messages':[projection], 'next_cursor':'next' if n == '2' else '',
                          'partial':True, 'more_stored':False, 'page_limit':1}})
    server = ThreadingHTTPServer(('127.0.0.1', 0), Connector)
    thread = threading.Thread(target=server.serve_forever, daemon=True); thread.start()
    try:
        store = SQLiteUserIOStore(tmp_path/'state.sqlite'); owner = store.owner().user_id
        store.register_account(account_id='max', provider='max', display_name='fixture',
                               can_read=True, can_reply=False, credential_ref='fixture')
        service = UserIOService(store, None, None)
        chat, _ = service.receive(InboxMessage('max','max-0-3','88','seed',1,peer_id='0'), route_id='max', account_ref='max')
        service.connector_registry = ConnectorRegistry({(owner,'max'):[HttpConnector(f'http://127.0.0.1:{server.server_port}',token='fixture')]})
        surface = UserIOMcpSurface(store,service)
        args = {'account_ref':'max','conversation_id':chat,'limit':1,'refresh':True}
        first = surface.dispatch('userio.messenger.history',args)
        assert first['ok'] and first['fresh'] and first['mode']=='provider'
        second = surface.dispatch('userio.messenger.history',{**args,'cursor':first['next_cursor']})
        assert second['ok'] and second['messages'][0]['text']==' wire 1\n'
        stored = surface.dispatch('userio.messenger.history',{'account_ref':'max','conversation_id':chat,'limit':10})
        assert stored['mode']=='stored' and not stored['fresh']
        assert [m['text'] for m in stored['messages']][-2:] == [' wire 1\n',' wire 2\n']
        assert len(requests)==2
        for code in (401,403):
            state['status']=code
            assert not surface.dispatch('userio.messenger.history',args)['ok']
        state['status']=200
        state['deny']=True
        assert not surface.dispatch('userio.messenger.history',args)['ok']
    finally:
        server.shutdown(); thread.join(); server.server_close()


def test_second_insert_failure_rolls_back_whole_page(tmp_path):
    from universal_userio.connector_live_history import refresh_history
    from universal_userio.messenger import Messenger
    store = SQLiteUserIOStore(tmp_path/'rollback.sqlite'); owner = store.owner().user_id
    store.register_account(account_id='max', provider='max', display_name='fixture',
                           can_read=True, can_reply=False, credential_ref='fixture')
    service = UserIOService(store, None, None)
    chat, _ = service.receive(InboxMessage('max','max-0-3','88','seed',1,peer_id='0'), route_id='max', account_ref='max')
    conv = store.conversation(chat, user_id=owner)
    prior_updated = store._connection.execute('SELECT updated_at FROM conversations WHERE user_id=? AND id=?', (owner,chat)).fetchone()[0]
    def item(n):
        return {'source':{'account_ref':'max','conversation_id':chat,'peer_id':'0','channel':'max',
                          'message_id':'max-0-'+n,'provider_message_id':n,'direction':'incoming'},
                'author':{'id':'88'},'text':'row '+n,'at':1700000000+int(n),'edited_at':0,'media':[]}
    class Registry:
        def execute(self, *args):
            return {'messages':[item('1'),item('2')], 'next_cursor':'next',
                    'partial':True,'more_stored':False,'page_limit':2}
    with store._connection:
        store._connection.execute("CREATE TRIGGER fail_second BEFORE INSERT ON messages WHEN NEW.message_id='max-0-2' BEGIN SELECT RAISE(ABORT, 'synthetic failure'); END")
    import pytest
    with pytest.raises(Exception, match='synthetic failure'):
        refresh_history(Messenger(store,service,store.owner()), Registry(), 'max', conv, 2, '')
    store.close()
    reopened = SQLiteUserIOStore(tmp_path/'rollback.sqlite')
    assert reopened.message('max-0-1', source='max', user_id=owner) is None
    assert reopened.message('max-0-2', source='max', user_id=owner) is None
    assert reopened.message('max-0-3', source='max', user_id=owner) is not None
    assert reopened._connection.execute('SELECT updated_at FROM conversations WHERE user_id=? AND id=?', (owner,chat)).fetchone()[0] == prior_updated
    reopened.close()


def test_bad_later_item_does_not_import_first(tmp_path):
    from universal_userio.connector_live_history import refresh_history
    from universal_userio.messenger import Messenger
    import pytest
    store = SQLiteUserIOStore(tmp_path/'malformed.sqlite'); owner = store.owner().user_id
    store.register_account(account_id='max', provider='max', display_name='fixture',
                           can_read=True, can_reply=False, credential_ref='fixture')
    service = UserIOService(store,None,None)
    chat, _ = service.receive(InboxMessage('max','max-0-3','88','seed',1,peer_id='0'),route_id='max',account_ref='max')
    def item(n, peer):
        return {'source':{'account_ref':'max','conversation_id':chat,'peer_id':peer,'channel':'max',
                          'message_id':'max-0-'+n,'provider_message_id':n,'direction':'incoming'},
                'author':{'id':'88'},'text':'row '+n,'at':1700000000+int(n),'edited_at':0,'media':[]}
    class Registry:
        def execute(self,*args):
            return {'messages':[item('1','0'),item('2','other')],'next_cursor':'',
                    'partial':True,'more_stored':False,'page_limit':2}
    with pytest.raises(ValueError,match='invalid_provider_history'):
        refresh_history(Messenger(store,service,store.owner()),Registry(),'max',store.conversation(chat),2,'')
    assert store.message('max-0-1',source='max',user_id=owner) is None


def test_registered_actual_max_adapter_refreshes_two_pages(tmp_path):
    from test_messenger_max import setup
    from universal_userio.max_connector import MaxReplyConnector
    from universal_userio.adapters import MaxChannelAdapter
    store, transport, service, chat, api = setup(tmp_path)
    owner = store.owner().user_id
    for n in range(124,128):
        transport.rows[n]={'id':str(n),'sender':'88','text':' wire '+str(n)+'\n','time':1700000000000+n*1000}
    connector = MaxReplyConnector(store,service,owner,'max','max',MaxChannelAdapter)
    service.connector_registry = ConnectorRegistry({(owner,'max'):[connector]})
    first = api.history('max',chat,limit=2,refresh=True)
    second = api.history('max',chat,limit=2,cursor=first['next_cursor'],refresh=True)
    assert [x['source']['provider_message_id'] for x in first['messages']] == ['126','127']
    assert [x['source']['provider_message_id'] for x in second['messages']] == ['124','125']
    assert not any(f['opcode'] in {64,92} for f in transport.calls)
    import pytest
    with pytest.raises(Exception): api.history('max',chat,limit=2,cursor='bad-cursor',refresh=True)


def test_refresh_selection_fails_closed_without_discovering_foreign_chat(tmp_path):
    from universal_userio.connector_contract import ConnectorError
    from universal_userio.messenger import Messenger
    import pytest
    store = SQLiteUserIOStore(tmp_path/'selection.sqlite'); owner = store.owner().user_id
    store.register_account(account_id='max',provider='max',display_name='fixture',can_read=True,can_reply=False,credential_ref='fixture')
    service = UserIOService(store,None,None)
    chat, _ = service.receive(InboxMessage('max','max-0-3','88','seed',1,peer_id='0'),route_id='max',account_ref='max')
    calls=[]
    class Connector:
        def __init__(self, capabilities, denied=False): self.caps=capabilities; self.denied=denied
        def capabilities(self): calls.append('discover'); return self.caps
        def execute(self, request):
            calls.append('execute')
            return {'version':1,'request_id':request['request_id'],'ok':False,'error':{'code':'forbidden'}}
    api=Messenger(store,service,store.owner())
    service.connector_registry=ConnectorRegistry({(owner,'max'):[Connector(['history'])]})
    with pytest.raises(ValueError,match='provider_history_unavailable'): api.history('max',chat,refresh=True)
    service.connector_registry=ConnectorRegistry({(owner,'max'):[Connector([])]})
    assert api.history('max',chat,refresh=False)['mode']=='stored'
    service.connector_registry=ConnectorRegistry({(owner,'max'):[Connector(['history.refresh']),Connector(['history.refresh'])]})
    with pytest.raises(ConnectorError,match='invalid_request'): api.history('max',chat,refresh=True)
    assert 'execute' not in calls
    service.connector_registry=ConnectorRegistry({(owner,'max'):[Connector(['history.refresh'])]})
    with pytest.raises(ConnectorError,match='forbidden'): api.history('max',chat,refresh=True)
    before=len(calls)
    with pytest.raises(KeyError): api.history('max','foreign',refresh=True)
    assert len(calls)==before
    from dataclasses import replace
    principal=replace(store.owner(), messenger_accounts=('max',), messenger_grants=(
        {'account_ref':'max','access':'read_only','chats':[{'conversation_id':'foreign','access':'read_only'}]},))
    surface=UserIOMcpSurface(store,service,principal)
    assert not surface.dispatch('userio.messenger.history',{'account_ref':'max','conversation_id':chat,'refresh':True})['ok']
    assert len(calls)==before


def test_external_mcp_rejects_late_mismatched_provider_identity(tmp_path):
    import os, signal, socket, subprocess, sys, time
    from urllib.error import URLError
    from urllib.request import Request, urlopen
    from universal_userio.personal_tokens import PersonalTokens
    store=SQLiteUserIOStore(tmp_path/'state.sqlite'); owner=store.owner().user_id
    store.register_account(account_id='max',provider='max',display_name='fixture',can_read=True,can_reply=False,credential_ref='fixture')
    service=UserIOService(store,None,None)
    chat,_=service.receive(InboxMessage('max','max-0-3','88','seed',1,peer_id='0'),route_id='max',account_ref='max')
    token=PersonalTokens(store).create(owner,'fixture',scope='scoped_messenger',grants=[
        {'account_ref':'max','access':'read_only','chats':[{'conversation_id':chat,'access':'read_only'}]}])['token']
    state={'bad':False}
    class Connector(BaseHTTPRequestHandler):
        def log_message(self,*_): pass
        def response(self,obj):
            data=json.dumps(obj).encode(); self.send_response(200); self.end_headers(); self.wfile.write(data)
        def do_GET(self): self.response({'version':1,'capabilities':['history.refresh']})
        def do_POST(self):
            request=json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            def item(mid,pid):
                return {'source':{'account_ref':'max','conversation_id':chat,'peer_id':'0','channel':'max',
                    'message_id':'max-0-'+mid,'provider_message_id':pid,'direction':'incoming'},
                    'author':{'id':'88'},'text':'row '+mid,'at':1700000000+int(mid),'edited_at':0,'media':[]}
            cursor=request['input']['cursor']
            messages=([item('4','4'),item('5','999')] if state['bad'] else
                      [item('1','1')] if cursor else [item('2','2')])
            self.response({'version':1,'request_id':request['request_id'],'ok':True,
                'result':{'messages':messages,'next_cursor':'next' if not cursor else '',
                          'partial':True,'more_stored':False,'page_limit':2}})
    connector=ThreadingHTTPServer(('127.0.0.1',0),Connector)
    thread=threading.Thread(target=connector.serve_forever,daemon=True); thread.start()
    token_file=tmp_path/'connector-token'; token_file.write_text('fixture-token')
    with socket.socket() as sock:
        sock.bind(('127.0.0.1',0)); port=sock.getsockname()[1]
    env={'PATH':os.environ['PATH'],'PYTHONPATH':os.path.join(os.getcwd(),'src'),'HOME':str(tmp_path),
         'USERIO_DB_PATH':str(tmp_path/'state.sqlite'),'USERIO_API_TOKEN':'fixture-service',
         'USERIO_AI_ENDPOINT':'http://127.0.0.1:1','USERIO_AI_TOKEN':'fixture-ai','USERIO_AI_MODEL':'fixture',
         'USERIO_PORT':str(port),'USERIO_OWNER_SEED_FILE':str(tmp_path/'absent'),
         'USERIO_CONNECTORS_V1':json.dumps([{'user_id':owner,'account_ref':'max',
             'url':f'http://127.0.0.1:{connector.server_port}','token_file':str(token_file)}])}
    proc=subprocess.Popen([os.environ.get('USERIO_TEST_PYTHON',sys.executable),'-m','universal_userio.runtime'],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE)
    def call(refresh=False,cursor=''):
        body={'jsonrpc':'2.0','id':1,'method':'tools/call','params':{'name':'userio.messenger.history',
              'arguments':{'account_ref':'max','conversation_id':chat,'limit':2,'cursor':cursor,'refresh':refresh}}}
        request=Request(f'http://127.0.0.1:{port}/mcp',data=json.dumps(body).encode(),
                        headers={'Authorization':'Bearer '+token,'Content-Type':'application/json'})
        with urlopen(request,timeout=2) as response:return json.load(response)['result']['structuredContent']
    try:
        for _ in range(150):
            try: first=call(True); break
            except URLError:
                if proc.poll() is not None: raise AssertionError(proc.stderr.read().decode())
                time.sleep(.02)
        else: raise AssertionError('runtime startup failed')
        assert first['ok'] and first['fresh'] and first['next_cursor']=='next'
        second=call(True,first['next_cursor']); assert second['ok'] and second['fresh']
        before=call(); assert before['ok'] and before['mode']=='stored'
        state['bad']=True
        bad=call(True); assert not bad['ok']
        after=call(); assert after==before
    finally:
        proc.send_signal(signal.SIGINT); proc.wait(timeout=10); proc.stderr.close()
        connector.shutdown(); thread.join(); connector.server_close(); store.close()


@pytest.mark.parametrize("case", ["author", "same-size", "size-change", "kind-change", "legacy"])
def test_telegram_history_preserves_voice_enrichment_and_forum_thread(tmp_path, case):
    """Metadata-only native refresh must not erase already enriched cache state."""
    store = SQLiteUserIOStore(tmp_path/'state.sqlite')
    owner = store.owner().user_id
    account, peer = 'telegram:123', '-1000000000042'
    store.register_account(account_id=account, provider='telegram', display_name='fixture',
                           can_read=True, can_reply=False, credential_ref='fixture')
    service = UserIOService(store, None, None)
    mid = account+'|'+peer+':8'
    enriched = {'kind':'voice','content_type':'audio/ogg','filename':'telegram-8.ogg','size':7,
                'src':'fixture-voice','attachment_id':'fixture-attachment','provider_ref':'8',
                'transcript':'synthetic transcript','transcription_status':'completed',
                'transcription_model':'fixture'}
    if case!='legacy': enriched['provider_media_id']='document:42'
    chat, _ = service.receive(InboxMessage('telegram',mid,'99','synthetic transcript',1700000008,
                                           peer_id=peer,conversation_kind='group',attachments=(enriched,)),
                              route_id='telegram', account_ref=account)
    before = store.attachments_for_message(source='telegram',message_id=mid,user_id=owner)
    assert before[0]['transcript']=='synthetic transcript'
    assert before[0]['attachment_id']=='fixture-attachment'
    state={'kind':'voice','size':7,'provider_ref':'8','provider_media_id':'document:42'}
    class Connector(BaseHTTPRequestHandler):
        def log_message(self, *_): pass
        def respond(self, obj):
            data=json.dumps(obj).encode(); self.send_response(200); self.end_headers(); self.wfile.write(data)
        def do_GET(self): self.respond({'version':1,'capabilities':['history.refresh']})
        def do_POST(self):
            request=json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            def item(n,thread,media):
                return {'source':{'account_ref':account,'conversation_id':chat,'peer_id':peer,
                    'channel':'telegram','message_id':account+'|'+peer+':'+n,'provider_message_id':n,
                    'direction':'incoming' if n=='8' else 'outgoing','thread_id':thread,'reply_to_provider_message_id':'7'},
                    'author':{'id':'99' if n=='8' else peer},'text':'caption' if n=='8' else 'forum reply',
                    'at':1700000000+int(n),'edited_at':0,'media':media}
            attachment={'kind':state['kind'],'size':state['size'],'content_type':'audio/ogg',
                        'filename':'telegram-file','provider_media_id':state['provider_media_id'],
                        'transcription_status':'not_requested'}
            if state['provider_ref'] is not None: attachment['provider_ref']=state['provider_ref']
            self.respond({'version':1,'request_id':request['request_id'],'ok':True,'result':{
                'messages':[item('8','', [attachment]),item('9','77',[])],
                'next_cursor':'','partial':False,'more_stored':False,'page_limit':2}})
    server=ThreadingHTTPServer(('127.0.0.1',0),Connector)
    thread=threading.Thread(target=server.serve_forever,daemon=True);thread.start()
    try:
        service.connector_registry=ConnectorRegistry({(owner,account):[
            HttpConnector(f'http://127.0.0.1:{server.server_port}',token='fixture')]})
        surface=UserIOMcpSurface(store,service)
        args={'account_ref':account,'conversation_id':chat,'limit':2,'refresh':True}
        result=surface.dispatch('userio.messenger.history',args)
        assert result['ok'] and result['fresh'], result
        preserved=[a for a in store.attachments_for_message(source='telegram',message_id=mid,user_id=owner)
                   if a['kind']!='telegram_routing']
        assert preserved==before
        assert store.message(mid,source='telegram',user_id=owner)['body']=='synthetic transcript'
        cached=surface.dispatch('userio.messenger.history',{**args,'refresh':False})
        forum=next(m for m in cached['messages'] if m['source']['provider_message_id']=='9')
        assert forum['source']['thread_id']=='77'
        assert forum['source']['reply_to_provider_message_id']=='7'
        if case=='author':
            assert forum['author']['id']==peer
        elif case=='legacy':
            # Keep the entire old cached snapshot; never bind unknown artwork
            # or transcript to a newly discovered native media identifier.
            assert preserved[0].get('provider_media_id') is None
        else:
            if case=='same-size':
                state.update(provider_media_id='document:99')
            elif case=='size-change':
                state.update(size=11)
            else:
                state.update(kind='document',size=11,provider_ref='different-ref')
            assert surface.dispatch('userio.messenger.history',args)['ok']
            changed=store.attachments_for_message(source='telegram',message_id=mid,user_id=owner)[0]
            assert changed['kind']==state['kind'] and changed['size']==state['size']
            assert changed['transcript'] is None and changed['attachment_id'] is None
            assert 'synthetic transcript' not in store.message(mid,source='telegram',user_id=owner)['body']
    finally:
        server.shutdown();thread.join();server.server_close();store.close()


def test_telegram_media_identity_additive_legacy_schema(tmp_path):
    import sqlite3
    path=tmp_path/'legacy.sqlite'
    store=SQLiteUserIOStore(path)
    owner=store.owner().user_id
    attachment={'kind':'voice','content_type':'audio/ogg','filename':'voice.ogg',
                'size':7,'provider_ref':'8','transcript':'legacy transcript',
                'transcription_status':'completed'}
    store.upsert_attachment(source='telegram',message_id='telegram:123|42:8',attachment=attachment,user_id=owner)
    store.close()
    with sqlite3.connect(path) as old:
        # Simulate the original on-disk schema that has all previous columns but
        # no native media identity, before opening it with the updated backend.
        old.execute('ALTER TABLE message_attachments DROP COLUMN provider_media_id')
    store=SQLiteUserIOStore(path)
    legacy=store.attachments_for_message(source='telegram',message_id='telegram:123|42:8',user_id=owner)[0]
    assert legacy['transcript']=='legacy transcript' and legacy.get('provider_media_id') is None
    store.upsert_attachment(source='telegram',message_id='telegram:123|42:8',
                            attachment={**attachment,'provider_media_id':'document:42'},user_id=owner)
    assert store.attachments_for_message(source='telegram',message_id='telegram:123|42:8',user_id=owner)[0]['provider_media_id']=='document:42'
    store.close()
    with sqlite3.connect(path) as old:
        # Old backend uses explicit column names; rollback can still read/write.
        old.execute("""INSERT OR REPLACE INTO message_attachments
            (user_id,source,message_id,idx,kind,content_type,filename,size,src,attachment_id,provider_ref,
             transcript,transcription_status,transcription_model)
            VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?)""",
            (owner,'telegram','telegram:123|42:8',0,'voice','audio/ogg','voice.ogg',
             7,None,None,'8','rollback read/write','completed',None))
        assert old.execute("SELECT transcript FROM message_attachments WHERE user_id=?",(owner,)).fetchone()[0]=='rollback read/write'
    store=SQLiteUserIOStore(path)
    rolled_back=store.attachments_for_message(source='telegram',message_id='telegram:123|42:8',user_id=owner)[0]
    assert rolled_back['transcript']=='rollback read/write'
    assert rolled_back.get('provider_media_id') is None
    store.close()
