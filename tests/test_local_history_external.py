"""Local MAX history through normal HTTP MCP and a synthetic transport."""
import json, os, signal, socket, subprocess, sys, time
from urllib.error import URLError
from urllib.request import Request, urlopen

from universal_userio.contracts import InboxMessage
from universal_userio.personal_tokens import PersonalTokens
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


def test_unregistered_max_public_mcp_two_pages(tmp_path):
    store=SQLiteUserIOStore(tmp_path/'state.sqlite');owner=store.owner().user_id;account='max:fixture'
    store.register_account(account_id=account,provider='max',display_name='fixture',can_read=True,can_reply=False,credential_ref='connector:fixture')
    service=UserIOService(store,None,None)
    chat,_=service.receive(InboxMessage('max',account+'|0:8','7','seed',1,peer_id='0'),route_id='max',account_ref=account)
    token=PersonalTokens(store).create(owner,'fixture',scope='scoped_messenger',grants=[{'account_ref':account,'access':'read_only',
        'chats':[{'conversation_id':chat,'access':'read_only'}]}])['token']
    store.close()
    with socket.socket() as sock:sock.bind(('127.0.0.1',0));port=sock.getsockname()[1]
    env={'PATH':os.environ['PATH'],'PYTHONPATH':os.path.join(os.getcwd(),'src'),'HOME':str(tmp_path),
         'USERIO_DB_PATH':str(tmp_path/'state.sqlite'),'USERIO_API_TOKEN':'fixture',
         'USERIO_AI_ENDPOINT':'http://127.0.0.1:1','USERIO_AI_TOKEN':'fixture','USERIO_AI_MODEL':'fixture',
         'USERIO_PORT':str(port),'USERIO_OWNER_SEED_FILE':str(tmp_path/'absent')}
    script="""from universal_userio import max_accounts, runtime
class Client:
 profile={'profile':{'contact':{'id':77}}}
 def history(self,peer,*,backward,before):
  assert peer=='0'
  return [r for r in [{'id':str(n),'sender':'7','time':1700000000000+n*1000,'text':'row '+str(n)} for n in [5,4,3,2,1]] if before is None or r['time']<before][:backward]
max_accounts.owned_client=lambda *args:Client()
runtime.main()
"""
    proc=subprocess.Popen([os.environ.get('USERIO_TEST_PYTHON',sys.executable),'-c',script],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE)
    def call(refresh=False,cursor=''):
        body={'jsonrpc':'2.0','id':1,'method':'tools/call','params':{'name':'userio.messenger.history',
              'arguments':{'account_ref':account,'conversation_id':chat,'refresh':refresh,'cursor':cursor,'limit':2}}}
        req=Request(f'http://127.0.0.1:{port}/mcp',data=json.dumps(body).encode(),headers={'Authorization':'Bearer '+token,'Content-Type':'application/json'})
        with urlopen(req,timeout=2) as response:return json.load(response)['result']['structuredContent']
    try:
        for _ in range(150):
            try:first=call(True);break
            except URLError:
                if proc.poll() is not None:raise AssertionError(proc.stderr.read().decode())
                time.sleep(.02)
        else:raise AssertionError('runtime startup failed')
        assert first['ok'] and first['fresh'] and first['next_cursor']
        second=call(True,first['next_cursor']);assert second['ok'] and second['fresh']
        assert [x['source']['provider_message_id'] for x in first['messages']]==['4','5']
        assert [x['source']['provider_message_id'] for x in second['messages']]==['2','3']
        assert call()['mode']=='stored' and not call(True,'invalid')['ok']
    finally:
        proc.send_signal(signal.SIGINT);proc.wait(timeout=10);proc.stderr.close()
