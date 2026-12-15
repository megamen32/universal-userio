"""Public MCP attachment compatibility against the ordinary synthetic Rust connector."""
import base64, hashlib, os, sqlite3, subprocess, tempfile
from pathlib import Path
from universal_userio.contracts import InboxMessage
from universal_userio.connector_contract import ConnectorRegistry, HttpConnector
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.mcp_transport import json_rpc_response
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

with tempfile.TemporaryDirectory() as directory:
    db=Path(directory)/'db'; token=Path(directory)/'token'; token.write_text('synthetic-token')
    store=SQLiteUserIOStore(db); service=UserIOService(store,None,None); owner=store.owner().user_id
    account='telegram:123'; peer='-1000000000042'
    store.register_account(account_id=account,provider='telegram',display_name='synthetic',can_read=True,can_reply=False,credential_ref='unused')
    chat,_=service.receive(InboxMessage('telegram',peer+':2','Synthetic','document',1,peer_id=peer,attachments=({'kind':'document','filename':'synthetic.txt','content_type':'text/plain','size':7},)),route_id='telegram',account_ref=account)
    mid=account+'|'+peer+':2'
    env=dict(os.environ,USERIO_CONNECTOR_DB=str(db),USERIO_CONNECTOR_USER=owner,USERIO_CONNECTOR_ACCOUNT=account,USERIO_CONNECTOR_TOKEN_FILE=str(token),USERIO_CONNECTOR_ADDR='127.0.0.1:0')
    process=subprocess.Popen([os.environ['TELEGRAM_VERIFIED_FIXTURE_BINARY']],stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True,env=env)
    try:
        address=process.stdout.readline().strip(); assert address, process.stderr.read()
        service.connector_registry=ConnectorRegistry({(owner,account):[HttpConnector('http://'+address,token='synthetic-token')]})
        surface=UserIOMcpSurface(store,service)
        def call(name,args):
            return json_rpc_response(surface,{'jsonrpc':'2.0','id':1,'method':'tools/call','params':{'name':name,'arguments':args}})['result']['structuredContent']
        media=call('userio.messenger.media',{'account_ref':account,'conversation_id':chat,'message_id':mid,'attachment_index':0})
        assert base64.b64decode(media['content']['dataBase64'])==b'example',media
        for ref in ('telegram:'+mid,mid):
            result=call('userio.channels.download',{'file_ref':ref})
            assert result['ok'] and base64.b64decode(result['file']['data'])==b'example',result
            assert result['file']['sha256']==hashlib.sha256(b'example').hexdigest()
        with sqlite3.connect(db) as conn:
            conn.execute('UPDATE messages SET message_id=? WHERE message_id=?',(peer+':2',mid))
            conn.execute('UPDATE message_attachments SET message_id=? WHERE message_id=?',(peer+':2',mid))
        result=call('userio.channels.download',{'file_ref':'telegram:'+peer+':2'})
        assert result['ok'] and base64.b64decode(result['file']['data'])==b'example',result
        print('PASS: combined MCP media and channels.download canonical and legacy references')
    finally:
        process.terminate(); process.wait(timeout=5)
