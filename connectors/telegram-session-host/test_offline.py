import hashlib
import json
import os
import socket
import subprocess
import threading
import time
from datetime import datetime, timedelta, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.request import Request, urlopen

from universal_userio.inbound_connector import ingest
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

ACCOUNT = 'telegram:123'


def message(mid, outgoing=False):
    return dict(type='message', id=mid, date='2026-12-26T02:00:00Z', message='test',
                peer_id=42, sender_id=None if outgoing else 42, outgoing=outgoing, media=None)


def test_passive(tmp_path):
    store = SQLiteUserIOStore(tmp_path / 'test.db')
    store.register_account(account_id=ACCOUNT, provider='telegram', display_name='test',
                           can_read=True, can_reply=True, credential_ref='fixture')
    service = UserIOService(store, None, None)
    entry = dict(user_id=store.owner().user_id, account_ref=ACCOUNT)

    def save(event):
        return ingest(service, entry, dict(account_id=ACCOUNT, route_id='telegram', event=event), time.time())

    save(dict(event_type='message_read', cursor='1', peer_id=42, max_id=8, inbox=False))
    event = dict(event_type='new_message', cursor='2', message=message(8, True), origin='connector')
    assert save(event)['cursor'] == '2'
    save(event)
    save(dict(event_type='new_message', cursor='3', message=message(9)))
    gap = save(dict(event_type='gap_detected', cursor='4'))
    assert gap['peers'] == {'42': 9}
    assert store._connection.execute('select direction,provider_read from messages where direction="outgoing"').fetchone()[1]
    assert store._connection.execute('select count(*) from messages').fetchone()[0] == 2
    save(dict(event_type='new_message', cursor='5', message=dict(message(11), peer_id=-77, sender_id=123)))
    assert store._connection.execute('select sender from messages where message_id=?',
                                     (ACCOUNT+'|-77:11',)).fetchone()[0] == '123'
    with store._connection as db:
        db.execute("update messages set body='edited', edited_at=received_at+10 where direction='outgoing'")
    assert save(event)['accepted'] is False
    assert db.execute("select body from messages where direction='outgoing'").fetchone()[0] == 'edited'


def test_host(tmp_path):
    events = [dict(cursor='1', event_type='new_message', message=message(7)),
              dict(cursor='2', event_type='new_message', message=message(7)),
              dict(cursor='3', event_type='message_read', peer_id=42, max_id=8, inbox=False, message_ids=[]),
              dict(cursor='4', event_type='gap_detected', gap_before=True, from_pts=2, to_pts=4),
              None, dict(cursor='6', event_type='new_message', message=message(8, True)),
              dict(cursor='7', event_type='new_message', message=message(12, True)),
              dict(cursor='8', event_type='new_message', message=message(13)),
              dict(cursor='9', event_type='message_read', peer_id=42, max_id=13, inbox=True, message_ids=[])]
    seen, sends, grants, reads = [], [], [], []
    forwarded = 'uio_' + hashlib.sha256(b'send_message:d').hexdigest()
    started, early, saved, finish = [threading.Event() for _ in range(4)]
    ack = 0

    class Handler(BaseHTTPRequestHandler):
        def answer(self, value, status=200):
            self.send_response(status)
            self.end_headers()
            self.wfile.write(json.dumps(value).encode())

        def do_GET(self):
            if self.path.endswith('/operations/send'):
                return self.answer(dict(operation_id='send', state='succeeded', result=message(8, True)))
            if 'operations:by-key' in self.path:
                if forwarded in self.path and forwarded in sends:
                    return self.answer(dict(operation=dict(state='succeeded', result=message(8, True))))
                if 'flood' in self.path:
                    return self.answer(dict(operation=dict(operation_id='op-flood', state='failed',
                        error=dict(code='peer_flood', telegram_error='PEER_FLOOD'))))
                if 'unknown' in self.path:
                    return self.answer(dict(state='running'))
                if 'lost' in self.path:
                    return self.answer(dict(operation=dict(state='succeeded', result=message(10, True))))
                return self.answer(dict(state='unknown'))
            assert 'events?' in self.path and 'timeout=30' in self.path and 'limit=500' in self.path
            if len(grants) == 1:
                return self.answer(dict(code='stale_grant'), 403)
            if ack == 4:
                return self.answer(dict(events=[], gap=True, cursor='5'))
            if ack == 5 and started.wait(.1):
                early.set()
            elif ack >= 5 and not (ack in (6, 7, 8) and 'unknown' in sends):
                time.sleep(.05)
                return self.answer(dict(events=[], gap=False))
            self.answer(dict(events=[events[ack]], gap=False))

        def do_POST(self):
            nonlocal ack
            body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            if self.path.endswith('/renew'):
                assert body == {'grant_epoch': 1}
                grants.append(body)
                return self.answer(dict(expires_at='2099-01-01T00:00:00Z'))
            if self.path.endswith('/grants'):
                grants.append(body)
                expiry = (datetime.now(timezone.utc) + timedelta(seconds=45)).isoformat()
                return self.answer(dict(account_handle=f'g{len(grants)}', grant_epoch=1,
                    expires_at=expiry if len(grants) >= 2 else '2099-01-01T00:00:00Z', event_cursor=str(ack),
                    methods=['send_message', 'get_messages', 'events.subscribe','join_channel','search_chats','get_entity','forward_messages','delete_messages'], capabilities=['rpc','events']))
            if self.path == '/v1/messages':
                event = body['event']
                seen.append(event)
                if len(seen) == 1:
                    saved.set()
                    finish.wait(5)
                return self.answer(dict(account_id=ACCOUNT, cursor=event['cursor'], peers={'42': 7}), 202)
            if self.path.endswith('/ack'):
                # Our own reading is acknowledged without troubling the sink.
                assert seen[-1]['cursor'] == body['cursor'] or body['cursor'] == '9'
                ack = int(body['cursor'])
                return self.answer(dict(cursor=str(ack), acknowledged=True))
            assert self.path.endswith('/operations')
            method, args = body['method'], body['arguments']
            if method in ('search_chats','join_channel','get_entity','forward_messages','delete_messages'):
                if method in ('join_channel','delete_messages','forward_messages'):
                    sends.append(method)
                group = dict(group=True, id=22, title='Public', member='join_channel' in sends)
                result = {'search_chats':[group,dict(group=False)], 'join_channel':{'accepted':True},
                          'get_entity':dict(id=42), 'forward_messages':[message(25,True)],
                          'delete_messages':{'affected':[]}}[method]
                return self.answer(dict(state='succeeded', result=result))
            if method == 'get_messages' and ack >= 8:
                if 'ids' in args:
                    mid = args['ids'][0]
                    result = [None] if 'delete_messages' in sends else [message(mid,mid==8)]
                else:
                    result = [] if args.get('offset_id') else [message(7)]
                return self.answer(dict(state='succeeded',result=result))
            if body['method'] == 'get_messages':
                reads.append(body)
                if ack == 3:
                    offset = body['arguments']['offset_id']
                    if len(reads) == 2:
                        return self.answer(dict(state='failed'))
                    return self.answer(dict(state='succeeded', result={0:[message(10)],
                        10:[message(9), message(8)], 8:[]}[offset]))
                return self.answer(dict(state='succeeded', result=[]))
            sends.append(body['operation_key'])
            if 'lost' in sends[-1]:
                return self.connection.close()
            if 'flood' in sends[-1]:
                return self.answer(dict(operation_id='op-flood', state='failed',
                    error=dict(code='peer_flood', telegram_error='PEER_FLOOD')))
            if 'unknown' in sends[-1]:
                return self.answer(dict(state='unknown'))
            started.set()
            assert early.wait(3)
            time.sleep(.1)
            self.answer(dict(state='queued', operation_id='send'), 202)

    server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        port = sock.getsockname()[1]
    base = f'http://127.0.0.1:{server.server_port}'
    env = dict(os.environ, HOST_URL=base, HOST_ACCOUNT='fixture', ACCOUNT_REF=ACCOUNT,
               USERIO_URL=base, PORT=str(port), CLAIMS=str(tmp_path/'claims'))
    for name in ('HOST_TOKEN_FILE','CONNECTOR_TOKEN_FILE','INBOUND_TOKEN_FILE'):
        env[name] = str(tmp_path/name)
        (tmp_path/name).write_text(name)

    def launch():
        return subprocess.Popen(['target/debug/telegram-session-host'], env=env)

    def execute(key, anchor=None):
        payload = dict(version=1, request_id=key+':1', account_ref=ACCOUNT, operation='reply',
                       input=dict(kind='draft', peer_ref='42', conversation_id='room', text='test', attachments=[]))
        payload['input']['reply_to'] = anchor
        req = Request(f'http://127.0.0.1:{port}/v1/execute', json.dumps(payload).encode(),
                      {'Authorization':'Bearer CONNECTOR_TOKEN_FILE','Content-Type':'application/json'})
        return json.load(urlopen(req, timeout=6))

    proc = launch()
    try:
        assert saved.wait(6) and ack == 0
        proc.kill()
        proc.wait()
        finish.set()
        proc = launch()
        for _ in range(100):
            if ack == 5:
                break
            time.sleep(.05)
        assert ack == 5 and [r['arguments']['offset_id'] for r in reads] == [0,10,10,8,0]
        assert {'grant_epoch': 1} in grants
        req = Request(f'http://127.0.0.1:{port}/v1/capabilities',
                      headers={'Authorization':'Bearer CONNECTOR_TOKEN_FILE'})
        caps = json.load(urlopen(req, timeout=3))['capabilities']
        assert {'reply','first_contact','group_reply','forward','delete_own','read_receipts'} <= set(caps)
        assert [e['message']['id'] for e in seen if e['cursor']=='4' and 'message' in e] == [8,9,10]
        assert seen[2]['message']['id'] == seen[1]['message']['id']
        assert seen[3]['event_type'] == 'message_read'
        assert execute('anchor', dict(message_ref='7', expected_text='wrong'))['error']['effect'] == 'none'
        assert execute('draft')['result']['message_ref'] == '8'
        assert execute('lost')['result']['message_ref'] == '10'
        for _ in range(2):
            assert execute('unknown')['error']['code'] == 'unknown'
        assert sends == ['draft','lost','unknown']
        for _ in range(60):
            if ack == 9:
                break
            time.sleep(.05)
        assert ack == 9 and seen[-3]['origin'] == 'connector'
        assert seen[-2]['origin'] == 'unattributed' and seen[-1]['message']['id'] == 13
        def call(op, **data):
            payload = dict(version=1,request_id='test',account_ref=ACCOUNT,operation=op,input=data)
            return json.load(urlopen(Request(f'http://127.0.0.1:{port}/v1/execute',json.dumps(payload).encode(),
                {'Authorization':'Bearer CONNECTOR_TOKEN_FILE'}),timeout=5))
        from universal_userio.connector_contract import ConnectorRegistry, HttpConnector
        from universal_userio.mcp_surface import UserIOMcpSurface
        store = SQLiteUserIOStore(tmp_path / 'mcp.db')
        store.register_account(account_id=ACCOUNT, provider='telegram', display_name='test',
                               can_read=True, can_reply=True, credential_ref='fixture')
        service = UserIOService(store, None, None)
        connector = HttpConnector(f'http://127.0.0.1:{port}',token='CONNECTOR_TOKEN_FILE')
        service.connector_registry = ConnectorRegistry({(store.owner().user_id,ACCOUNT):[connector]})
        surface = UserIOMcpSurface(store,service)
        def read(operation, **data):
            return surface.dispatch('userio.messenger.account_read',dict(account_ref=ACCOUNT,operation=operation,**data))
        assert read('flags')['flags']['read_receipts']
        assert not read('delete_own',peer_ref='42',message_ref='8')['ok']
        # A refusal of the whole account keeps its reason, once, and stays readable.
        assert read('account_events')['result']['restrictions'] == []
        for _ in range(2):
            assert execute('flood')['error']['code'] == 'unknown'
        held = read('account_events')['result']
        assert held['events'] == [] and len(held['restrictions']) == 1
        assert held['restrictions'][0]['reason'] == 'first_contact_blocked'
        assert held['restrictions'][0]['code'] == 'PEER_FLOOD'
        assert held['restrictions'][0]['wait_seconds'] is None
        assert abs(held['restrictions'][0]['at'] - time.time()) < 60
        feed = read('account_events',after=0)['result']
        assert [e['type'] for e in feed['events']] == ['incoming','read','gap','gap','outgoing','outgoing','incoming']
        assert feed['events'][1]['through']=='8' and feed['events'][-2]['origin']=='unattributed'
        assert call('reconcile',peer_ref='42',request_id='draft')['result']['message_ref']=='8'
        assert not call('reconcile',peer_ref='43',request_id='draft')['ok']
        assert not call('delete_own',peer_ref='42',message_ref='7',request_id='a')['ok']
        assert call('delete_own',peer_ref='42',message_ref='8',request_id='b')['result']['deleted']
        assert call('history_page',peer_ref='42')['result']['next_cursor']=='7'
        assert not call('history_page',peer_ref='-1000000000022',cursor='7')['result']['messages']
        assert len(call('search_groups',query='Public')['result']['groups'])==1
        assert call('join_group',peer_ref='-1000000000022',query='Public',request_id='c')['result']['member']
        assert call('profile',peer_ref='42')['result']['profile']['id']==42
        assert call('contact.resolve',username='katya')['result']=={'peer_id':'42','name':'','username':'katya'}
        assert not call('contact.resolve',username='not a name')['ok']
        assert read('conversation',peer_ref='42')['ok'] is False
        assert read('profile',peer_ref='42',identifier='katya')['result']['profile']['id']==42
        assert read('conversation',peer_ref='42')['result']['conversation_id']
        assert call('forward',peer_ref='42',original={'peer_ref':'43','message_ref':'7'},text='test',request_id='d')['result']['message_ref']=='25'
        assert call('reconcile',peer_ref='42',request_id='d')['result']['message_ref']=='8'
        assert not call('reconcile',peer_ref='43',request_id='d')['ok']
        assert not call('reconcile',peer_ref='42',request_id='never')['ok']
    finally:
        finish.set()
        proc.kill()
        proc.wait()
        server.shutdown()
        server.server_close()
