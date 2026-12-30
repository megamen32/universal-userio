"""External MCP native fixture. The binary and database contain synthetic data only."""
import base64
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
from universal_userio.contracts import InboxMessage
from universal_userio.connector_contract import ConnectorRegistry, HttpConnector
from universal_userio.mcp_compaction import compact_tool_result
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.mcp_transport import json_rpc_response
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

def shown(key, value):
    """What an MCP reader gets: tool answers leave out empty fields; the connector itself answers in full."""
    return compact_tool_result("userio.channels.read", {key: value})[key]


with tempfile.TemporaryDirectory() as directory:
    store = SQLiteUserIOStore(Path(directory) / 'store.sqlite')
    service = UserIOService(store, None, None)
    account = 'synthetic-account'
    store.register_account(account_id=account, provider='telegram', display_name='Synthetic', can_read=True, can_reply=False, credential_ref='unused')
    chat, _ = service.receive(InboxMessage('telegram','1:1','Synthetic','stored poll',1,peer_id='1'),route_id='telegram',account_ref=account)
    service.receive(InboxMessage('telegram','1:2','Synthetic','stored document',2,peer_id='1',attachments=({'kind':'document','filename':'synthetic.txt','content_type':'text/plain','size':7},)),route_id='telegram',account_ref=account)
    message_id = account + '|1:2'
    expected_chat = store.conversation(chat, user_id=store.owner().user_id, text_limit=65536)
    expected_message = store.message(message_id, source='telegram', user_id=store.owner().user_id, text_limit=65536)
    env = dict(os.environ, USERIO_TEST_CHAT=chat, USERIO_TEST_ACCOUNT=account, USERIO_TEST_CHAT_PROJECTION=json.dumps(expected_chat), USERIO_TEST_MESSAGE_PROJECTION=json.dumps(expected_message))
    process = subprocess.Popen([os.environ['TELEGRAM_NATIVE_FIXTURE_BINARY']], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env)
    try:
        address = process.stdout.readline().strip()
        if not address: raise RuntimeError(process.stderr.read())
        connector = HttpConnector('http://' + address, token='synthetic-token')
        service.connector_registry = ConnectorRegistry({(store.owner().user_id,account):[connector]})
        surface = UserIOMcpSurface(store,service)
        def call(name, arguments):
            response = json_rpc_response(surface, {'jsonrpc':'2.0','id':1,'method':'tools/call','params':{'name':name,'arguments':arguments}})
            return response['result']['structuredContent']
        result = call('userio.channels.read',{'channel':'telegram','chat_id':chat})['chat']
        message = result['messages'][0]
        expected_chat['messages'][0]['body'] = 'Synthetic message'
        expected_chat['messages'][0]['received_at'] = 0
        expected_chat['messages'][0]['poll'] = message['poll']
        expected_chat['messages'][1]['body'] = 'Synthetic message'
        expected_chat['messages'][1]['received_at'] = 0
        for item in [*expected_chat['messages'], expected_message]:
            item.update(outgoing=False, edited=False, has_attachments=True)
        assert result == shown('chat', expected_chat), (result, expected_chat)
        assert message['body'] == 'Synthetic message'
        assert message['poll']['question'] == 'Synthetic question?'
        assert message['poll']['options'][0] == {'text':'Yes','votes':3}
        assert 'recent_voters' not in str(result)
        msg = call('userio.channels.read',{'channel':'telegram','message_id':message_id})['message']
        expected_message['body'] = 'Synthetic message'
        expected_message['received_at'] = 0
        assert msg == shown('message', expected_message), (msg, expected_message)
        result = call('userio.messenger.media',{'account_ref':account,'conversation_id':chat,'message_id':message_id,'attachment_index':0})
        content = result['content']
        assert base64.b64decode(content['dataBase64']) == b'example'
        assert content['mimeType'] == 'text/plain' and content['sha256'] == hashlib.sha256(b'example').hexdigest()
        source = {'account_ref':account,'conversation_id':chat,'peer_id':'1','channel':'telegram','message_id':message_id,'provider_message_id':'2'}
        projected = {'source':source,'media':[{'attachment_index':0,'message_id':message_id,'kind':'document','filename':'synthetic.txt','content_type':'text/plain','size':7}]}
        request = {'version':1,'request_id':'test','account_ref':account,'operation':'download','input':{'message':projected,'attachment_index':0}}
        assert connector.execute(request)['ok']
        source['peer_id'] = '2'
        assert connector.execute(request)['error']['code'] == 'forbidden'
        source['peer_id'] = '1'
        request['account_ref'] = 'other'
        assert connector.execute(request)['error']['code'] == 'forbidden'
        request['account_ref'] = account
        del source['provider_message_id']
        assert connector.execute(request)['error']['code'] == 'invalid_request'
        source['provider_message_id'] = '2'
        del projected['media'][0]['filename']
        assert connector.execute(request)['error']['code'] == 'invalid_request'
        projected['media'] = []
        assert connector.execute(request)['error']['code'] == 'invalid_request'
        print('PASS: real MCP native poll, scoped media and exact bytes')
    finally:
        process.terminate()
        process.wait(timeout=5)
