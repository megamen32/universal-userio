"""Exercise the public MCP through the ordinary connector with disposable data."""
import json
import base64
import hashlib
import os
from pathlib import Path
import subprocess
import tempfile
import urllib.error
import urllib.request
from universal_userio.contracts import InboxMessage
from universal_userio.connector_contract import ConnectorRegistry, HttpConnector
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.mcp_transport import json_rpc_response
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

with tempfile.TemporaryDirectory() as directory:
    db = Path(directory) / 'store.sqlite'
    token = Path(directory) / 'token'
    token.write_text('synthetic-token')
    invocations = Path(directory) / 'invocations'
    effects = Path(directory) / 'effects'
    store = SQLiteUserIOStore(db)
    service = UserIOService(store, None, None)
    owner = store.owner().user_id
    account = 'telegram:123'
    peer = '-1000000000042'
    store.register_account(account_id=account, provider='telegram', display_name='Synthetic', can_read=True, can_reply=True, credential_ref='unused')
    chat, _ = service.receive(InboxMessage('telegram', peer + ':1', 'Synthetic', 'offline', 1, peer_id=peer), route_id='telegram', account_ref=account)
    service.receive(InboxMessage('telegram', peer + ':2', 'Synthetic', 'second', 2, peer_id=peer, attachments=({'kind':'document','filename':'synthetic.txt','content_type':'text/plain','size':7},)), route_id='telegram', account_ref=account)
    service.receive(InboxMessage('telegram', peer + ':3', 'Synthetic', 'third', 3, peer_id=peer), route_id='telegram', account_ref=account)
    service.receive(InboxMessage('telegram', peer + ':4', 'Synthetic', 'mismatch', 4, peer_id=peer, attachments=({'kind':'document','filename':'synthetic.txt','content_type':'text/plain','size':8},)), route_id='telegram', account_ref=account)
    other_chat, _ = service.receive(InboxMessage('telegram', '-1000000000043:1', 'Other', 'other', 1, peer_id='-1000000000043'), route_id='telegram', account_ref=account)
    message_id = account + '|' + peer + ':1'
    draft_effects=Path(directory)/'draft-effects'
    button_effects=Path(directory)/'button-effects'
    reply_effects=Path(directory)/'reply-effects'
    env = dict(os.environ, USERIO_CONNECTOR_DB=str(db), USERIO_CONNECTOR_USER=owner, USERIO_CONNECTOR_ACCOUNT=account, USERIO_CONNECTOR_TOKEN_FILE=str(token), USERIO_CONNECTOR_ADDR='127.0.0.1:0', USERIO_TEST_INVOCATIONS=str(invocations), USERIO_TEST_EFFECTS=str(effects), USERIO_CONNECTOR_ENABLE_REACT='1', USERIO_CONNECTOR_REACT_JOURNAL_DIR=directory,USERIO_TEST_DRAFT='1',USERIO_TEST_DRAFT_EFFECTS=str(draft_effects),USERIO_TEST_REPLY_ANCHOR='1',USERIO_TEST_REPLY_EFFECTS=str(reply_effects),USERIO_TEST_BUTTON_EFFECTS=str(button_effects))
    process = subprocess.Popen([os.environ['TELEGRAM_VERIFIED_FIXTURE_BINARY']], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env)
    try:
        address = process.stdout.readline().strip()
        if not address:
            raise RuntimeError(process.stderr.read())
        url = 'http://' + address
        try:
            urllib.request.urlopen(url + '/v1/capabilities')
            raise AssertionError('unauthenticated request accepted')
        except urllib.error.HTTPError as error:
            assert error.code == 401
        connector = HttpConnector(url, token='synthetic-token')
        capabilities = connector.capabilities()
        assert 'button_click' in capabilities, capabilities
        service.connector_registry = ConnectorRegistry({(owner, account): [connector]})
        surface = UserIOMcpSurface(store, service)
        prepared=surface.dispatch('userio.messages.prepare',{'conversation_id':chat,'text':'synthetic reply','request_id':'synthetic-draft-0001'})
        assert prepared['ok'], prepared
        assert not effects.exists()
        sent=surface.dispatch('userio.messages.send',{'draft_id':prepared['draft_id'],'confirm':True,'expected_text':'synthetic reply','expected_chat_id':chat,'expected_attachments':[]})
        assert sent.get('sent'), sent
        assert draft_effects.read_text().splitlines()==['effect']
        assert not reply_effects.exists()
        import sqlite3
        with sqlite3.connect(db) as conn:
            generation=conn.execute('SELECT delivery_attempt_generation FROM drafts WHERE id=?',(prepared['draft_id'],)).fetchone()[0]
        draft_input={'kind':'draft','conversation_id':chat,'peer_ref':peer,'text':'synthetic reply','reply_to':None,'attachments':[]}
        draft_request={'version':1,'request_id':prepared['draft_id']+':'+str(generation),'account_ref':account,'operation':'reply','input':draft_input}
        repeated=connector.execute(draft_request)
        assert repeated['ok'] and repeated['result']['message_ref']=='77', repeated
        assert draft_effects.read_text().splitlines()==['effect']
        with sqlite3.connect(db) as conn:
            for draft_id in ('anchor-draft','anchor-mismatch','anchor-malformed','anchor-missing'):
                conn.execute("INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at,delivery_state,delivery_attempt_generation) VALUES(?,?,?,?,?,?,?,?)",
                    (owner,draft_id,chat,'synthetic reply','sending',0,'claimed',1))
            # The quoted message lives in topic 1; drafts carry provider ids, as connector_draft.py sends them.
            conn.execute("UPDATE messages SET provider_thread_id='1' WHERE message_id=?",(message_id,))
        anchor={'message_ref':'1','expected_text':'anchor text','thread_ref':'1'}
        anchor_request={'version':1,'request_id':'anchor-draft:1','account_ref':account,'operation':'reply',
            'input':{**draft_input,'reply_to':anchor}}
        anchored=connector.execute(anchor_request)
        assert anchored.get('ok'), anchored
        assert draft_effects.read_text().splitlines()==['effect','effect']
        assert reply_effects.read_text().splitlines()==['1/Some(1)']
        changed_anchor={**anchor_request,'request_id':'anchor-draft:1','input':{**anchor_request['input'],
            'reply_to':{**anchor,'expected_text':'changed'}}}
        assert not connector.execute(changed_anchor)['ok']
        mismatch={**anchor_request,'request_id':'anchor-mismatch:1','input':{**anchor_request['input'],
            'reply_to':{**anchor,'expected_text':'stale quote'}}}
        mismatch_result=connector.execute(mismatch)
        assert mismatch_result['error']['code']=='invalid_request' and mismatch_result['error']['effect']=='none', mismatch_result
        malformed={**anchor_request,'request_id':'anchor-malformed:1','input':{**anchor_request['input'],
            'reply_to':{**anchor,'expected_text':''}}}
        malformed_result=connector.execute(malformed)
        assert malformed_result['error']['code']=='invalid_request' and malformed_result['error']['effect']=='none', malformed_result
        # The anchor exists in the exact enrolled local scope. The synthetic
        # GetMessages fixture returns its ordinary message instead of this id,
        # so each request reaches the provider lookup and proves non-submission.
        missing_id='999999999'
        missing_chat, accepted=service.receive(
            InboxMessage('telegram', peer+':'+missing_id, 'Synthetic', 'missing fixture', 5, peer_id=peer),
            route_id='telegram', account_ref=account)
        assert accepted and missing_chat==chat
        missing={**anchor_request,'request_id':'anchor-missing:1','input':{**anchor_request['input'],
            'reply_to':{**anchor,'message_ref':missing_id}}}
        for _ in range(2):
            before=invocations.read_text().splitlines().count('ad8c9a23')  # synthetic GetMessages
            missing_result=connector.execute(missing)
            assert missing_result['error']['code']=='not_found' and missing_result['error']['effect']=='none', missing_result
            assert invocations.read_text().splitlines().count('ad8c9a23')==before+1
        assert draft_effects.read_text().splitlines()==['effect','effect']
        assert reply_effects.read_text().splitlines()==['1/Some(1)']
        for identity,changed in enumerate(({'text':'altered reply'},{'peer_ref':'-1000000000043'},{'attachments':[{'filename':'x'}]},{'reply_to':{'message_ref':'1'}})):
            test={**draft_request,'input':{**draft_input,**changed}}
            if identity: test['request_id']=prepared['draft_id']+':'+str(generation+identity)
            assert not connector.execute(test)['ok'], test
            assert draft_effects.read_text().splitlines()==['effect','effect']
        assert b'synthetic reply' not in (Path(directory)/'reaction-claims.sqlite').read_bytes()
        process.terminate(); process.wait(timeout=5)
        process=subprocess.Popen([os.environ['TELEGRAM_VERIFIED_FIXTURE_BINARY']],stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True,env=env)
        connector=HttpConnector('http://'+process.stdout.readline().strip(),token='synthetic-token')
        assert connector.execute(draft_request)['result']==repeated['result']
        assert draft_effects.read_text().splitlines()==['effect','effect']
        from concurrent.futures import ThreadPoolExecutor
        with ThreadPoolExecutor(max_workers=8) as pool:
            duplicates=list(pool.map(lambda _: connector.execute(draft_request),range(8)))
        assert all(item['ok'] and item['result']==repeated['result'] for item in duplicates)
        assert draft_effects.read_text().splitlines()==['effect','effect']
        with sqlite3.connect(db) as conn:
            conn.execute("INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at,delivery_state,delivery_attempt_generation) VALUES(?,?,?,?,?,?,?,?)",(owner,'draft_lost',chat,'synthetic reply','sending',0,'claimed',1))
        lost={**draft_request,'request_id':'draft_lost:1'}
        process.terminate(); process.wait(timeout=5)
        process=subprocess.Popen([os.environ['TELEGRAM_VERIFIED_FIXTURE_BINARY']],stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True,env={**env,'USERIO_TEST_DRAFT_EXIT':'after'})
        connector=HttpConnector('http://'+process.stdout.readline().strip(),token='synthetic-token',timeout=3)
        try: connector.execute(lost)
        except Exception: pass
        assert process.wait(timeout=5)==74
        assert draft_effects.read_text().splitlines()==['effect','effect','effect']
        process=subprocess.Popen([os.environ['TELEGRAM_VERIFIED_FIXTURE_BINARY']],stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True,env=env)
        connector=HttpConnector('http://'+process.stdout.readline().strip(),token='synthetic-token')
        lost_retry=connector.execute(lost)
        assert not lost_retry['ok'] and lost_retry['error']['code']=='unknown', lost_retry
        assert draft_effects.read_text().splitlines()==['effect','effect','effect']
        service.connector_registry=ConnectorRegistry({(owner,account):[connector]})
        reaction = json_rpc_response(surface, {'jsonrpc':'2.0','id':10,'method':'tools/call','params':{'name':'userio.messenger.safe_action','arguments':{'account_ref':account,'conversation_id':chat,'source_message_id':message_id,'action':'react','payload':{'emoji':'👍'},'request_id':'synthetic-react-00001'}}})['result']['structuredContent']
        assert reaction.get('action',{}).get('status')=='accepted', reaction  # exact independent readback proves state
        import sqlite3
        with sqlite3.connect(db) as conn:
            envelope=json.loads(conn.execute('SELECT envelope FROM messenger_actions WHERE request_id=?',('synthetic-react-00001',)).fetchone()[0])
        request={'version':1,'request_id':'synthetic-react-00001','operation':'react','account_ref':account,'input':envelope}
        replay=connector.execute(request)
        assert replay['ok'] and replay['result']['receipt']==reaction['action']['receipt']['receipt'], (replay,reaction)
        assert invocations.read_text().splitlines().count('d30d78d4')==1
        # Exercise the actual public tool, including the connector preflight;
        # never manufacture callback bytes from a test-side action envelope.
        button_args={'account_ref':account,'conversation_id':chat,'source_message_id':message_id,
            'row':0,'column':0,'button_text':'Open','request_id':'synthetic-button-00001'}
        def click(args):
            return json_rpc_response(surface, {'jsonrpc':'2.0','id':11,'method':'tools/call',
                'params':{'name':'userio.messenger.button_click','arguments':args}})['result']['structuredContent']
        stale=click({**button_args,'button_text':'Stale','request_id':'synthetic-button-stale'})
        assert stale['ok'] is False, stale
        foreign=click({**button_args,'conversation_id':other_chat,'request_id':'synthetic-button-cross'})
        assert foreign['ok'] is False, foreign
        assert not button_effects.exists()
        button=click(button_args)
        assert button.get('ok') and button['action']['status']=='accepted', button
        assert button_effects.read_text().splitlines()==['effect']
        repeated_button=click(button_args)
        assert repeated_button['action']['receipt']==button['action']['receipt'], repeated_button
        assert button_effects.read_text().splitlines()==['effect']
        env.pop('USERIO_TEST_REPLY_ANCHOR')
        process.terminate(); process.wait(timeout=5)
        process=subprocess.Popen([os.environ['TELEGRAM_VERIFIED_FIXTURE_BINARY']],stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True,env=env)
        connector=HttpConnector('http://'+process.stdout.readline().strip(),token='synthetic-token')
        assert connector.execute(request)['result']==replay['result']
        assert effects.read_text().splitlines()==['effect']
        for stage in ('before','after'):
            pending={**request,'request_id':'synthetic-react-'+stage+'-001','input':{**envelope,'request_id':'synthetic-react-'+stage+'-001'}}
            process.terminate(); process.wait(timeout=5)
            process=subprocess.Popen([os.environ['TELEGRAM_VERIFIED_FIXTURE_BINARY']],stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True,env={**env,'USERIO_TEST_REACTION_EXIT':stage})
            connector=HttpConnector('http://'+process.stdout.readline().strip(),token='synthetic-token',timeout=3)
            try: connector.execute(pending)
            except Exception: pass
            process.wait(timeout=5)
            count=len(effects.read_text().splitlines())
            process=subprocess.Popen([os.environ['TELEGRAM_VERIFIED_FIXTURE_BINARY']],stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True,env=env)
            connector=HttpConnector('http://'+process.stdout.readline().strip(),token='synthetic-token')
            assert not connector.execute(pending)['ok']
            assert len(effects.read_text().splitlines())==count
        assert effects.read_text().splitlines()==['effect','effect']
        from concurrent.futures import ThreadPoolExecutor
        first={**request,'request_id':'synthetic-react-concurrent-01','input':{**envelope,'request_id':'synthetic-react-concurrent-01'}}
        with ThreadPoolExecutor(max_workers=8) as pool:
            concurrent=list(pool.map(lambda _: connector.execute(first),range(8)))
        assert all(r['ok'] for r in concurrent)
        assert len({r['result']['receipt'] for r in concurrent})==1
        assert effects.read_text().splitlines()==['effect','effect','effect']
        for setting in ('USERIO_TEST_NO_READBACK','USERIO_TEST_INCOMPLETE'):
            pending={**request,'request_id':'synthetic-'+setting+'-001','input':{**envelope,'request_id':'synthetic-'+setting+'-001'}}
            process.terminate(); process.wait(timeout=5)
            process=subprocess.Popen([os.environ['TELEGRAM_VERIFIED_FIXTURE_BINARY']],stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True,env={**env,setting:'1'})
            connector=HttpConnector('http://'+process.stdout.readline().strip(),token='synthetic-token')
            before=len(effects.read_text().splitlines())
            assert not connector.execute(pending)['ok']
            after=len(effects.read_text().splitlines())
            assert after-before==(1 if setting=='USERIO_TEST_NO_READBACK' else 0)
            assert not connector.execute(pending)['ok']
            assert len(effects.read_text().splitlines())==after
        service.connector_registry=ConnectorRegistry({(owner,account):[connector]})
        altered={**request,'input':{**envelope,'payload':{'emoji':'👎'}}}
        assert not connector.execute(altered)['ok']
        changed={**request,'input':{**envelope,'source_message_id':account+'|'+peer+':3','source_provider_message_id':'3'}}
        assert not connector.execute(changed)['ok']
        unsafe={**request,'request_id':'synthetic-react-unsafe-01','input':{**envelope,'request_id':'synthetic-react-unsafe-01'}}
        Path(directory).chmod(0o755)
        assert not connector.execute(unsafe)['ok']
        Path(directory).chmod(0o700)
        assert effects.read_text().splitlines()==['effect']*4
        request['input']={**envelope,'peer_id':'wrong'}
        assert not connector.execute(request)['ok']
        assert invocations.read_text().splitlines().count('d30d78d4')==5
        service.connector_registry=ConnectorRegistry({(owner,account):[connector]})
        media = json_rpc_response(surface, {'jsonrpc':'2.0','id':3,'method':'tools/call','params':{'name':'userio.messenger.media','arguments':{'account_ref':account,'conversation_id':chat,'message_id':account+'|'+peer+':2','attachment_index':0}}})['result']['structuredContent']
        assert base64.b64decode(media['content']['dataBase64']) == b'example', media
        assert media['content']['bytes']==7 and media['content']['sha256']==hashlib.sha256(b'example').hexdigest()
        assert media['provider_read_acknowledged'] is False
        import sqlite3
        with sqlite3.connect(db) as conn:
            conn.execute('UPDATE message_attachments SET size=NULL WHERE message_id=?',(account+'|'+peer+':2',))
        legacy_metadata = json_rpc_response(surface, {'jsonrpc':'2.0','id':11,'method':'tools/call','params':{'name':'userio.messenger.media','arguments':{'account_ref':account,'conversation_id':chat,'message_id':account+'|'+peer+':2','attachment_index':0}}})['result']['structuredContent']
        assert base64.b64decode(legacy_metadata['content']['dataBase64']) == b'example', legacy_metadata
        with sqlite3.connect(db) as conn:
            conn.execute('UPDATE message_attachments SET size=7 WHERE message_id=?',(account+'|'+peer+':2',))
        calls_before=invocations.read_text().splitlines()
        assert not json_rpc_response(surface, {'jsonrpc':'2.0','id':7,'method':'tools/call','params':{'name':'userio.messenger.media','arguments':{'account_ref':'telegram:456','conversation_id':chat,'message_id':account+'|'+peer+':2','attachment_index':0}}})['result']['structuredContent']['ok']
        assert not json_rpc_response(surface, {'jsonrpc':'2.0','id':4,'method':'tools/call','params':{'name':'userio.messenger.media','arguments':{'account_ref':account,'conversation_id':other_chat,'message_id':account+'|'+peer+':2','attachment_index':0}}})['result']['structuredContent']['ok']
        assert not json_rpc_response(surface, {'jsonrpc':'2.0','id':5,'method':'tools/call','params':{'name':'userio.messenger.media','arguments':{'account_ref':account,'conversation_id':chat,'message_id':account+'|'+peer+':2','attachment_index':1}}})['result']['structuredContent']['ok']
        import sqlite3
        with sqlite3.connect(db) as conn:
            conn.execute('UPDATE message_attachments SET size=20971521 WHERE message_id=?',(account+'|'+peer+':2',))
        oversized = json_rpc_response(surface, {'jsonrpc':'2.0','id':6,'method':'tools/call','params':{'name':'userio.messenger.media','arguments':{'account_ref':account,'conversation_id':chat,'message_id':account+'|'+peer+':2','attachment_index':0}}})['result']['structuredContent']
        assert not oversized['ok']
        assert invocations.read_text().splitlines()==calls_before, 'locally denied requests invoked provider'
        mismatch = json_rpc_response(surface, {'jsonrpc':'2.0','id':9,'method':'tools/call','params':{'name':'userio.messenger.media','arguments':{'account_ref':account,'conversation_id':chat,'message_id':account+'|'+peer+':4','attachment_index':0}}})['result']['structuredContent']
        assert not mismatch['ok']
        assert invocations.read_text().splitlines()[len(calls_before):]==['ad8c9a23','be5335be']
        with sqlite3.connect(db) as conn:
            conn.execute('UPDATE message_attachments SET size=7 WHERE message_id=?',(account+'|'+peer+':2',))
            conn.execute('UPDATE messages SET message_id=? WHERE message_id=?',(peer+':2',account+'|'+peer+':2'))
            conn.execute('UPDATE message_attachments SET message_id=? WHERE message_id=?',(peer+':2',account+'|'+peer+':2'))
        legacy = json_rpc_response(surface, {'jsonrpc':'2.0','id':8,'method':'tools/call','params':{'name':'userio.messenger.media','arguments':{'account_ref':account,'conversation_id':chat,'message_id':peer+':2','attachment_index':0}}})['result']['structuredContent']
        assert base64.b64decode(legacy['content']['dataBase64'])==b'example', legacy
        assert legacy['content']['sha256']==hashlib.sha256(b'example').hexdigest()
        history = json_rpc_response(surface, {'jsonrpc':'2.0','id':2,'method':'tools/call','params':{'name':'userio.channels.read','arguments':{'channel':'telegram','chat_id':chat}}})['result']['structuredContent']['chat']
        assert len(history['messages']) == 1
        assert history['messages'][0]['body'] == 'Synthetic message', history
        assert history['messages'][0]['poll']['total_voters'] == 4
        response = json_rpc_response(surface, {'jsonrpc':'2.0','id':1,'method':'tools/call','params':{'name':'userio.channels.read','arguments':{'channel':'telegram','message_id':message_id}}})
        result = response['result']['structuredContent']['message']
        assert result['message_id'] == message_id and result['body'] == 'Synthetic message', result
        assert result['poll']['question'] == 'Synthetic question?'
        assert result['poll']['options'] == [{'text':'Yes','votes':3}, {'text':'No','votes':1}]
        assert result['poll']['total_voters'] == 4
        assert 'recent_voters' not in json.dumps(result)
        request = {'version':1,'request_id':'test','operation':'channels.read','account_ref':account,'input':{'message_id':message_id}}
        assert connector.execute(request)['ok']
        request['input'] = {'chat_id':other_chat}
        assert connector.execute(request)['error']['code'] == 'unavailable'
        request['input'] = {'chat_id':'missing'}
        assert connector.execute(request)['error']['code'] == 'not_found'
        request['input'] = {'chat_id':chat, 'peer_id':peer}
        assert connector.execute(request)['error']['code'] == 'invalid_request'
        request['input'] = {'message_id':message_id}
        request['account_ref'] = 'telegram:456'
        assert connector.execute(request)['error']['code'] == 'forbidden'
        request['account_ref'] = account
        request['input'] = {'message_id':account + '|' + peer + ':999'}
        assert not connector.execute(request)['ok']
        request['input'] = {'message_id':account + '|' + peer + ':3'}
        assert not connector.execute(request)['ok']  # fixture returns message 1, never message 3
        request['input'] = {'message_id':message_id, 'peer_id':peer}
        assert connector.execute(request)['error']['code'] == 'invalid_request'
        process.terminate(); process.wait(timeout=5)
        process=subprocess.Popen([os.environ['TELEGRAM_VERIFIED_FIXTURE_BINARY']],stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True,env=env)
        connector=HttpConnector('http://'+process.stdout.readline().strip(),token='synthetic-token')
        service.connector_registry=ConnectorRegistry({(owner,account):[connector]})
        direct, _ = service.receive(InboxMessage('telegram', '99:1', 'Synthetic direct', 'offline', 1, peer_id='99'), route_id='telegram', account_ref=account)
        assert store.conversation(direct, user_id=owner)['peer_id'] == '99'
        prepared = surface.dispatch('userio.messages.prepare', {'conversation_id':direct,'text':'synthetic reply','request_id':'synthetic-direct-draft-0001'})
        result = surface.dispatch('userio.messages.send', {'draft_id':prepared['draft_id'],'confirm':True,'expected_text':'synthetic reply','expected_chat_id':direct,'expected_attachments':[]})
        assert result.get('sent'), result
        readback = json_rpc_response(surface, {'jsonrpc':'2.0','id':12,'method':'tools/call','params':{'name':'userio.channels.read','arguments':{'channel':'telegram','chat_id':direct,'include_images':False}}})['result']['structuredContent']['chat']
        assert len(readback['messages']) == 1, readback
        native_only = readback['messages'][0]
        assert native_only['message_id'] == account + '|99:7', native_only
        assert native_only['body'] == 'synthetic reply', native_only
        assert native_only['outgoing'] is True and native_only['direction'] == 'outgoing', native_only
        print('PASS: MCP to authenticated ordinary connector to verified synthetic poll')
    finally:
        process.terminate()
        process.wait(timeout=5)
