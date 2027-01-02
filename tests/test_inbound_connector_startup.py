"""Loopback acceptance of one narrowly bound connector ingress credential."""
import json
import os
from pathlib import Path
import signal
import socket
import sqlite3
import subprocess
import sys
import time
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.error import HTTPError, URLError
from urllib.request import Request, urlopen

from universal_userio.contracts import InboxMessage
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


def test_inbound_replay_accepts_existing_legacy_message_without_duplicate(tmp_path):
    from universal_userio.inbound_connector import ingest
    store = SQLiteUserIOStore(tmp_path / 'legacy.sqlite')
    account = 'telegram:123'
    store.register_account(account_id=account, provider='telegram', display_name='fixture',
                           can_read=True, can_reply=False, credential_ref='fixture')
    service = UserIOService(store, None, None)
    chat, _ = service.receive(InboxMessage('telegram', '42:1', 'old name', 'old message', 1, peer_id='42'),
                              route_id='telegram', account_ref=account)
    store._connection.execute("UPDATE messages SET message_id='42:1' WHERE message_id=?", (account + '|42:1',))
    store._connection.commit()
    entry = {'user_id': store.owner().user_id, 'account_ref': account}
    payload = {'route_id': 'telegram', 'account_id': account, 'message': {
        'schema': 'universal.inbox.message.v1', 'source': 'telegram', 'message_id': account + '|42:1',
        'sender': 'new name', 'peer_id': '42', 'body': 'old message', 'direction': 'incoming'}}
    receipt = ingest(service, entry, payload, 2)
    assert receipt['accepted'] is False and receipt['message_id'] == account + '|42:1'
    assert len(store.conversation(chat, user_id=entry['user_id'])['messages']) == 1


def test_older_native_delivery_after_history_edit_preserves_newer_message(tmp_path, caplog):
    import pytest
    from universal_userio.inbound_connector import ingest
    store = SQLiteUserIOStore(tmp_path / 'history-race.sqlite')
    user=store.owner().user_id
    account='telegram:123'
    store.register_account(account_id=account, provider='telegram', display_name='fixture',
                           can_read=True, can_reply=False, credential_ref='fixture')
    service=UserIOService(store,None,None)
    chat,_=service.receive(InboxMessage('telegram','42:1','42','seed',1,peer_id='42'),
                           route_id='telegram', account_ref=account)
    mid=account+'|42:2'
    store.ingest_history_page([InboxMessage('telegram',mid,'42','newer edit',2,peer_id='42',
                                          reconciliation=True,edited_at=4)],
                              conversation=store.conversation(chat,user_id=user),
                              user_id=user,account_ref=account)
    entry={'user_id':user,'account_ref':account}
    native={'schema':'universal.inbox.message.v1','source':'telegram','message_id':mid,
            'sender':'42','peer_id':'42','body':'original message','direction':'incoming',
            'received_at':2}
    payload={'route_id':'telegram','account_id':account,'message':native}
    from universal_userio.inbound_connector import _ingest_locked
    with caplog.at_level('INFO', logger='universal_userio.inbound_connector'):
        receipt=ingest(service,entry,payload,5)
        placeholder = {**payload, 'message': {**native, 'body': '[Voice message]'}}
        voice_receipt = _ingest_locked(service,entry,placeholder,5)
    assert receipt['accepted'] is False and voice_receipt['accepted'] is False
    assert caplog.messages == [
        'Telegram ingress skipped reason=superseded_native_delivery',
        'Telegram ingress skipped reason=voice_placeholder_would_replace_transcript',
    ]
    saved=store.message(mid,source='telegram',user_id=user)
    assert saved['body']=='newer edit' and saved['edited_at']==4
    # Another queued delivery can now progress, but a cross-account replay cannot.
    assert ingest(service,entry,{**payload,'message':{**native,'message_id':account+'|42:3',
                                                      'body':'next','received_at':3}},6)['accepted']
    with pytest.raises(PermissionError):
        ingest(service,entry,{**payload,'account_id':'telegram:456'},7)
    assert store.message(mid,source='telegram',user_id=user)['body']=='newer edit'
    store.close()


def test_inbound_credential_is_account_and_room_bound(tmp_path):
    db = tmp_path / 'fixture.sqlite'
    store = SQLiteUserIOStore(db)
    owner = store.owner().user_id
    account = 'telegram:123'
    store.register_account(account_id=account, provider='telegram', display_name='fixture',
                           can_read=True, can_reply=False, credential_ref='fixture')
    service = UserIOService(store, None, None)
    chat, _ = service.receive(InboxMessage('telegram', '42:1', 'fixture', 'seed', 1, peer_id='42'),
                              route_id='telegram', account_ref=account)
    rust_chat, _ = service.receive(InboxMessage('telegram', '1:1', 'fixture', 'seed', 1, peer_id='1'),
                                   route_id='telegram', account_ref=account)
    secret = tmp_path / 'inbound-secret'
    secret.write_text('synthetic-inbound-secret')
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        port = sock.getsockname()[1]
    env = {'PATH': os.environ['PATH'], 'PYTHONPATH': str(Path(__file__).parents[1] / 'src'),
           'HOME': str(tmp_path), 'USERIO_DB_PATH': str(db), 'USERIO_API_TOKEN': 'synthetic-service',
           'USERIO_AI_ENDPOINT': 'http://127.0.0.1:1', 'USERIO_AI_TOKEN': 'fixture-ai',
           'USERIO_AI_MODEL': 'fixture', 'USERIO_PORT': str(port), 'USERIO_OWNER_SEED_FILE': str(tmp_path / 'absent'),
           'USERIO_INBOUND_CONNECTORS': json.dumps([{'user_id': owner, 'account_ref': account,
                                                    'token_file': str(secret)}])}
    startup = ('import runpy; import universal_userio.native_fast_agent as agent; '
               'agent.FastAgentDraftGenerator = lambda **kwargs: None; '
               'runpy.run_module("universal_userio.runtime", run_name="__main__")')
    process = subprocess.Popen([os.environ.get('USERIO_TEST_PYTHON', sys.executable), '-c', startup],
                               env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    payload = {'route_id': 'telegram', 'account_id': account, 'message': {
        'schema': 'universal.inbox.message.v1', 'source': 'telegram', 'message_id': account + '|42:2',
        'sender': 'fixture', 'peer_id': '42', 'body': 'synthetic update', 'direction': 'incoming'}}
    def call(path, data=None, token='synthetic-inbound-secret'):
        body = None if data is None else json.dumps(data).encode()
        req = Request(f'http://127.0.0.1:{port}' + path, data=body,
                      headers={'Authorization': 'Bearer ' + token, 'Content-Type': 'application/json'})
        try:
            with urlopen(req, timeout=3) as response: return response.status, json.load(response)
        except HTTPError as error: return error.code, json.load(error)
    try:
        for _ in range(150):
            try:
                status, result = call('/v1/messages', payload)
                break
            except URLError:
                if process.poll() is not None: raise AssertionError(process.stderr.read().decode())
                time.sleep(.02)
        else: raise AssertionError('application did not start')
        assert status == 202 and result['accepted'] is True
        assert result['account_id'] == account and result['message_id'] == payload['message']['message_id']
        status, result = call('/v1/messages', payload)
        assert status == 202 and result['accepted'] is False
        assert result['account_id'] == account and result['message_id'] == payload['message']['message_id']
        renamed = {**payload, 'message': {**payload['message'], 'sender': 'renamed fixture'}}
        status, result = call('/v1/messages', renamed)
        assert status == 202 and result['accepted'] is False
        for changed in ({**payload, 'account_id': 'telegram:other'},
                        {**payload, 'route_id': 'other'},
                        {**payload, 'message': {**payload['message'], 'direction': 'outgoing'}}):
            assert call('/v1/messages', changed)[0] in (403, 404)
        new_peer = {**payload, 'message': {**payload['message'], 'peer_id': '99', 'message_id': account + '|99:2'}}
        status, result = call('/v1/messages', new_peer)
        assert status == 202 and result['accepted'] is True
        assert store.conversation(result['conversation_id'], user_id=owner)['peer_id'] == '99'
        labelled = {**payload, 'message': {**payload['message'], 'sender': '42', 'body': 'another update', 'message_id': account + '|42:3'}}
        status, _ = call('/v1/messages', labelled)
        assert status == 202
        assert store.conversation(chat, user_id=owner)['sender'] == 'fixture'
        photo = {**payload, 'message': {**payload['message'], 'message_id': account + '|99:4',
                 'peer_id': '99', 'body': '', 'attachments': [{'kind': 'photo', 'content_type': 'image/jpeg'}]}}
        status, result = call('/v1/messages', photo)
        assert status == 202
        stored = store.message(photo['message']['message_id'], source='telegram', user_id=owner)
        assert stored['conversation_id'] == result['conversation_id']
        assert store.attachments_for_message(source='telegram', message_id=photo['message']['message_id'], user_id=owner)[0]['kind'] == 'photo'
        assert call('/v1/accounts')[0] in (401, 403)
        assert call('/v1/messages/prepare', {})[0] in (401, 403)
        assert any(item['body'] == 'synthetic update' for item in store.conversation(chat, user_id=owner)['messages'])
        binary = os.environ.get('USERIO_INCOMING_FIXTURE_BINARY')
        if binary:
            for mode in ('map-document', 'map-service'):
                result = subprocess.run([binary, str(port), str(secret), mode], timeout=10, capture_output=True, text=True, check=True)
                projected = json.loads(result.stdout)
                status, receipt = call('/v1/messages', projected)
                assert status == 202 and receipt['conversation_id'] == rust_chat
                stored = store.message(projected['message']['message_id'], source='telegram', user_id=owner)
                if mode == 'map-document':
                    assert store.attachments_for_message(source='telegram', message_id=stored['message_id'], user_id=owner)[0]['filename'] == 'synthetic.txt'
                else:
                    assert 'New title' in stored['body']
            observed = []
            substitute = [None]
            receipt_entered = threading.Event()
            release_receipt = threading.Event()
            class Observer(BaseHTTPRequestHandler):
                def log_message(self, *_): pass
                def do_POST(self):
                    body = self.rfile.read(int(self.headers['Content-Length']))
                    observed.append((self.path, json.loads(body)))
                    req = Request(f'http://127.0.0.1:{port}' + self.path, data=body,
                                  headers={'Authorization': self.headers['Authorization'], 'Content-Type': 'application/json'})
                    with urlopen(req, timeout=3) as response:
                        raw = response.read()
                        if substitute[0]=='barrier':
                            receipt_entered.set()
                            assert release_receipt.wait(timeout=10)
                        if substitute[0]:
                            receipt=json.loads(raw)
                            if substitute[0]=='missing-account': receipt.pop('account_id')
                            elif substitute[0]=='wrong-account': receipt['account_id']='telegram:999'
                            elif substitute[0]=='missing-message': receipt.pop('message_id')
                            elif substitute[0]=='wrong-message': receipt['message_id']='telegram:123|1:999'
                            elif substitute[0]=='missing-chat': receipt.pop('conversation_id')
                            elif substitute[0]=='wrong-chat': receipt['conversation_id']='different-conversation'
                            raw=json.dumps(receipt).encode()
                            if substitute[0]=='malformed': raw=b'{'
                            if substitute[0]=='oversized': raw=b'x'*9000
                            if substitute[0]=='lost' or (substitute[0]=='lost-second' and json.loads(body)['message']['message_id'].endswith('|1:21')) or (substitute[0]=='lost-page' and json.loads(body)['message']['message_id'].endswith('|1:31')):
                                self.close_connection=True; return
                        self.send_response(500 if substitute[0]=='refused' else response.status)
                        self.send_header('Content-Length', str(len(raw)))
                        self.end_headers()
                        self.wfile.write(raw)
            observer = ThreadingHTTPServer(('127.0.0.1', 0), Observer)
            observer_thread = threading.Thread(target=observer.serve_forever)
            observer_thread.start()
            try:
                def run_fixture(mode, root):
                    return subprocess.run([binary, str(observer.server_port), str(secret), mode, str(root), rust_chat], timeout=10, capture_output=True, text=True)
                configured_root=tmp_path / 'configured-state'
                configured_root.mkdir(mode=0o700)
                connector_secret=tmp_path / 'connector-secret'
                connector_secret.write_text('synthetic-connector-secret')
                configured_env={**os.environ, 'USERIO_CONNECTOR_USER':owner,
                                'USERIO_CONNECTOR_ACCOUNT':account, 'USERIO_CONNECTOR_DB':str(db),
                                'USERIO_CONNECTOR_TOKEN_FILE':str(connector_secret),
                                'USERIO_CONNECTOR_INBOUND_BINDING':json.dumps({'account_ref':account,
                                    'peer_id':'1','conversation_id':rust_chat,
                                    'port':str(observer.server_port),'token_file':str(secret)})}
                configured=subprocess.run([binary, str(observer.server_port), str(secret), 'guarded-config',
                                           str(configured_root), rust_chat], env=configured_env,
                                          timeout=10, capture_output=True, text=True)
                assert configured.returncode == 0, configured.stderr + configured.stdout
                assert 'guarded_case_passed' in configured.stdout
                status, public_history=call('/v1/conversations/' + rust_chat, token='synthetic-service')
                assert status == 200
                assert sum(item['message_id'] == account + '|1:2' for item in public_history['messages']) == 1
                refuse_root=tmp_path / 'guarded-refusal'
                refuse_root.mkdir(mode=0o700)
                assert run_fixture('sequence-seed',refuse_root).returncode==0
                before=len(observed)
                refused=run_fixture('guarded-refuse',refuse_root)
                assert refused.returncode==0 and 'startup_refused=true' in refused.stdout and 'stop_completed=true' not in refused.stdout
                assert len(observed)==before
                assert 'stream_pts=10' in run_fixture('sequence-inspect',refuse_root).stdout
                guarded_root=tmp_path / 'guarded-state'
                guarded_root.mkdir(mode=0o700)
                assert run_fixture('sequence-seed',guarded_root).returncode == 0
                substitute[0]='barrier'
                guarded=subprocess.Popen([binary,str(observer.server_port),str(secret),'guarded-stop',str(guarded_root),rust_chat],stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True)
                stop_requested=threading.Event()
                stop_completed=threading.Event()
                second_accepted=threading.Event()
                output=[]
                def read_guarded():
                    for line in guarded.stdout:
                        output.append(line)
                        if 'stop_requested=true' in line: stop_requested.set()
                        if 'stop_completed=true' in line: stop_completed.set()
                        if 'second_accepted=true' in line: second_accepted.set()
                reader=threading.Thread(target=read_guarded)
                reader.start()
                try:
                    assert receipt_entered.wait(5), 'guarded consumer did not reach receipt'
                    assert second_accepted.wait(5), 'second input was not accepted'
                    assert stop_requested.wait(5), 'actual stop not requested'
                    assert not stop_completed.wait(1), 'actual stop acknowledged before receipt'
                    assert guarded.poll() is None, 'stop completed before receipt'
                    contender=run_fixture('sequence',guarded_root)
                    assert contender.returncode != 0, 'owner released before receipt'
                finally:
                    release_receipt.set()
                guarded.wait(timeout=10)
                reader.join(timeout=5)
                stdout=''.join(output)
                stderr=guarded.stderr.read()
                assert guarded.returncode == 0, (stdout,stderr)
                assert 'stop_drained=true' in stdout
                state=run_fixture('sequence-inspect',guarded_root).stdout
                assert 'stream_pts=12' in state and 'stream_qts=1' in state
                # Ownership handover under the same receipt barrier: the coordinator may only
                # release the guarded consumer after its receipt, then prove candidate and
                # rollback readback through the connector admission read.
                handover_binary = os.environ['USERIO_HANDOVER_FIXTURE']
                handover_root = tmp_path / 'handover-state'
                handover_root.mkdir(mode=0o700)
                assert run_fixture('sequence-seed', handover_root).returncode == 0
                (handover_root / 'token').write_text('synthetic')
                for name in ('old', 'candidate', 'bad'):
                    with sqlite3.connect(handover_root / f'{name}.sqlite') as handover_db:
                        handover_db.executescript("""
                            CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,can_read INTEGER,enabled INTEGER);
                            CREATE TABLE conversations(user_id TEXT,id TEXT,account_ref TEXT,source TEXT);
                            CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,sender TEXT,body TEXT,direction TEXT,received_at TEXT,seen_at TEXT,edited_at TEXT,provider_read INTEGER,provider_reply_to TEXT,provider_thread_id TEXT,deleted_at TEXT);
                            CREATE TABLE message_attachments(user_id TEXT,source TEXT,message_id TEXT,idx INTEGER,kind TEXT,content_type TEXT,filename TEXT,size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,transcript TEXT,transcription_status TEXT,transcription_model TEXT);
                            INSERT INTO provider_accounts VALUES('synthetic','telegram:123','telegram',1,1);
                            INSERT INTO conversations VALUES('synthetic','room','telegram:123','telegram');
                        """)
                        handover_db.execute('INSERT INTO messages(user_id,source,message_id,conversation_id,body) VALUES(?,?,?,?,?)', ('synthetic','telegram','fixture','room',name))
                        if name == 'bad': handover_db.execute('UPDATE provider_accounts SET can_read=0')
                receipt_entered.clear()
                release_receipt.clear()
                handover = subprocess.Popen([handover_binary, str(handover_root), 'receipt-barrier', binary,
                                             str(observer.server_port), str(secret), rust_chat],
                                            cwd=Path(__file__).parents[1] / 'connectors' / 'telegram-grammers',
                                            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
                handover_requested = threading.Event()
                handover_completed = threading.Event()
                transition_started = threading.Event()
                handover_output = []
                def read_handover():
                    for line in handover.stdout:
                        handover_output.append(line)
                        if 'stop_requested=true' in line: handover_requested.set()
                        if 'stop_completed=true' in line: handover_completed.set()
                        if 'transition_started=true' in line: transition_started.set()
                handover_reader = threading.Thread(target=read_handover)
                handover_reader.start()
                try:
                    assert receipt_entered.wait(5), 'guarded consumer did not reach receipt'
                    assert handover_requested.wait(5), 'actual stop not requested'
                    assert transition_started.wait(5), 'coordinator did not start transition'
                    assert not handover_completed.wait(1), 'actual stop acknowledged before receipt'
                    assert handover.poll() is None, 'stop completed before receipt'
                    contender = run_fixture('sequence', handover_root)
                    assert contender.returncode != 0, 'owner released before receipt'
                finally:
                    release_receipt.set()
                handover.wait(timeout=10)
                handover_reader.join(timeout=5)
                handover_stdout = ''.join(handover_output)
                assert handover.returncode == 0, (handover_stdout, handover.stderr.read())
                assert 'stop_drained=true' in handover_stdout
                assert 'candidate_read=true' in handover_stdout, handover_stdout
                assert 'rollback_read=true' in handover_stdout, handover_stdout
                substitute[0]=None
                cancel_root=tmp_path / 'guarded-cancel-state'
                cancel_root.mkdir(mode=0o700)
                assert run_fixture('sequence-seed',cancel_root).returncode==0
                receipt_entered.clear()
                release_receipt.clear()
                substitute[0]='barrier'
                cancelled=subprocess.Popen([binary,str(observer.server_port),str(secret),'guarded-cancel',str(cancel_root),rust_chat],stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True)
                cancelled_line=threading.Event()
                consumer_exited=threading.Event()
                def read_cancelled():
                    for line in cancelled.stdout:
                        if 'lifecycle_cancelled=true' in line: cancelled_line.set()
                        if 'consumer_exited=true' in line: consumer_exited.set()
                cancel_reader=threading.Thread(target=read_cancelled)
                cancel_reader.start()
                try:
                    assert receipt_entered.wait(5), 'cancellation fixture did not reach receipt'
                    assert cancelled_line.wait(5), 'lifecycle cancellation not observed'
                    assert run_fixture('sequence',cancel_root).returncode != 0, 'ownership released while worker still active'
                finally:
                    release_receipt.set()
                assert consumer_exited.wait(5), 'consumer did not terminate'
                cancelled.wait(timeout=10)
                cancel_reader.join(timeout=5)
                assert cancelled.returncode==0, cancelled.stderr.read()
                substitute[0]=None
                state=run_fixture('sequence-inspect',cancel_root).stdout
                assert 'stream_pts=11' in state
                before=len(observed)
                resumed=run_fixture('sequence-other',cancel_root)
                assert resumed.returncode != 0 and 'ownership unavailable' not in resumed.stderr
                assert len(observed)==before
                assert 'stream_pts=11' in run_fixture('sequence-inspect',cancel_root).stdout
                original_snapshot=list(observed)
                replay_observed=[]
                class ReplayObserver(BaseHTTPRequestHandler):
                    def log_message(self, *_): pass
                    def do_POST(self):
                        body=self.rfile.read(int(self.headers['Content-Length']))
                        replay_observed.append(json.loads(body))
                        req=Request(f'http://127.0.0.1:{port}'+self.path,data=body,headers={'Authorization':self.headers['Authorization'],'Content-Type':'application/json'})
                        with urlopen(req,timeout=3) as response:
                            raw=response.read()
                            self.send_response(response.status)
                            self.send_header('Content-Length',str(len(raw)))
                            self.end_headers()
                            self.wfile.write(raw)
                replay_observer=ThreadingHTTPServer(('127.0.0.1',0),ReplayObserver)
                replay_thread=threading.Thread(target=replay_observer.serve_forever)
                replay_thread.start()
                try:
                    replay=subprocess.run([binary,str(replay_observer.server_port),str(secret),'guarded-replay',str(cancel_root),rust_chat],timeout=10,capture_output=True,text=True)
                    assert replay.returncode==0, replay.stderr
                    assert [entry['message']['message_id'] for entry in replay_observed] == [account+'|1:61']
                    assert observed==original_snapshot
                finally:
                    replay_observer.shutdown()
                    replay_observer.server_close()
                    replay_thread.join()
                assert 'stream_pts=12' in run_fixture('sequence-inspect',cancel_root).stdout
                for mode in ('guarded-idle','guarded-failed'):
                    substitute[0]='refused' if mode=='guarded-failed' else None
                    result=run_fixture(mode,guarded_root)
                    assert result.returncode==0 and 'guarded_case_passed' in result.stdout, (mode,result.stderr)
                    assert 'stream_pts=12' in run_fixture('sequence-inspect',guarded_root).stdout
                substitute[0]=None
                recovery_guarded=tmp_path / 'guarded-recovery'
                recovery_guarded.mkdir(mode=0o700)
                assert run_fixture('sequence-seed',recovery_guarded).returncode==0
                before=len(observed)
                substitute[0]='lost-page'
                first=run_fixture('guarded-recover',recovery_guarded)
                assert first.returncode != 0
                assert [entry['message']['message_id'] for _,entry in observed[before:]] == [account+'|1:30',account+'|1:31']
                assert 'stream_pts=10' in run_fixture('sequence-inspect',recovery_guarded).stdout
                substitute[0]=None
                replay=run_fixture('guarded-recover',recovery_guarded)
                assert replay.returncode==0, replay.stderr
                assert 'stream_pts=14' in run_fixture('sequence-inspect',recovery_guarded).stdout
                sequence_root=tmp_path / 'sequence-state'
                sequence_root.mkdir(mode=0o700)
                substitute[0]='wrong-chat'
                rejected=run_fixture('sequence',sequence_root)
                assert rejected.returncode != 0
                substitute[0]=None
                reopened=run_fixture('sequence-inspect',sequence_root)
                assert 'stream_pts=10' in reopened.stdout, reopened.stdout
                assert 'stream_qts=1' in reopened.stdout and 'gap_incomplete=true' in reopened.stdout
                for mode in ('sequence-gap','sequence-other'):
                    before=len(observed)
                    assert run_fixture(mode,sequence_root).returncode != 0
                    assert len(observed)==before
                    assert 'stream_pts=10' in run_fixture('sequence-inspect',sequence_root).stdout
                delivered=run_fixture('sequence',sequence_root)
                assert delivered.returncode == 0, delivered.stderr
                reopened=run_fixture('sequence-inspect',sequence_root)
                assert reopened.returncode == 0, reopened.stderr
                assert 'stream_pts=11' in reopened.stdout, reopened.stdout
                assert 'stream_qts=1' in reopened.stdout and 'gap_incomplete=true' in reopened.stdout
                recovery_root=tmp_path / 'recovery-state'
                recovery_root.mkdir(mode=0o700)
                assert run_fixture('sequence-seed',recovery_root).returncode == 0
                baseline=run_fixture('sequence-inspect',recovery_root)
                assert 'stream_pts=10' in baseline.stdout and 'stream_qts=1' in baseline.stdout
                for mode in ('recover-partial', 'recover-too-long', 'recover-state', 'recover-scope', 'recover-unsupported'):
                    before=len(observed)
                    rejected=run_fixture(mode,recovery_root)
                    assert rejected.returncode != 0 and 'fixture rejection confirmed' in rejected.stderr
                    assert len(observed)==before
                    state=run_fixture('sequence-inspect',recovery_root).stdout
                    assert 'stream_pts=10' in state and 'stream_qts=1' in state and 'gap_incomplete=true' in state
                before=len(observed)
                substitute[0]='lost'
                assert run_fixture('recover',recovery_root).returncode != 0
                assert [entry['message']['message_id'] for _,entry in observed[before:]] == [account+'|1:3']
                substitute[0]=None
                interrupted=run_fixture('sequence-inspect',recovery_root)
                assert 'stream_pts=10' in interrupted.stdout and 'gap_incomplete=true' in interrupted.stdout
                result=run_fixture('recover',recovery_root)
                assert result.returncode == 0, result.stderr
                assert [entry['message']['message_id'] for _,entry in observed[before:]] == [account+'|1:3',account+'|1:3',account+'|1:4']
                assert 'stream_pts=12' in run_fixture('sequence-inspect',recovery_root).stdout
                multi_root=tmp_path / 'multi-recovery-state'
                multi_root.mkdir(mode=0o700)
                assert run_fixture('sequence-seed',multi_root).returncode == 0
                before=len(observed)
                substitute[0]='lost-second'
                interrupted=run_fixture('recover-multi',multi_root)
                assert interrupted.returncode != 0
                assert [entry['message']['message_id'] for _,entry in observed[before:]] == [account+'|1:20',account+'|1:21']
                state=run_fixture('sequence-inspect',multi_root).stdout
                assert 'stream_pts=10' in state and 'stream_qts=1' in state and 'channel_77_pts=9' in state and 'gap_incomplete=true' in state
                substitute[0]=None
                result=run_fixture('recover-multi',multi_root)
                assert result.returncode == 0, result.stderr
                assert [entry['message']['message_id'] for _,entry in observed[before:]] == [account+'|1:20',account+'|1:21',account+'|1:20',account+'|1:21',account+'|1:22',account+'|1:23']
                state=run_fixture('sequence-inspect',multi_root).stdout
                assert 'stream_pts=14' in state and 'stream_qts=1' in state and 'channel_77_pts=9' in state and 'gap_incomplete=true' in state
                page_root=tmp_path / 'page-recovery-state'
                page_root.mkdir(mode=0o700)
                assert run_fixture('sequence-seed',page_root).returncode == 0
                before=len(observed)
                substitute[0]='lost-page'
                interrupted=run_fixture('recover-pages',page_root)
                assert interrupted.returncode != 0
                assert [entry['message']['message_id'] for _,entry in observed[before:]] == [account+'|1:30',account+'|1:31'], interrupted.stderr
                state=run_fixture('sequence-inspect',page_root).stdout
                assert 'stream_pts=10' in state and 'stream_qts=1' in state and 'channel_77_pts=9' in state and 'gap_incomplete=true' in state
                substitute[0]=None
                result=run_fixture('recover-pages',page_root)
                assert result.returncode == 0, result.stderr
                state=run_fixture('sequence-inspect',page_root).stdout
                assert 'stream_pts=14' in state and 'stream_qts=1' in state and 'channel_77_pts=9' in state and 'gap_incomplete=true' in state
                for mode in ('recover-pages-stall','recover-pages-unrelated','recover-pages-unsupported'):
                    root=tmp_path / mode
                    root.mkdir(mode=0o700)
                    assert run_fixture('sequence-seed',root).returncode == 0
                    before=len(observed)
                    result=run_fixture(mode,root)
                    assert result.returncode != 0 and 'fixture rejection confirmed' in result.stderr
                    assert len(observed)==before
                    state=run_fixture('sequence-inspect',root).stdout
                    assert 'stream_pts=10' in state and 'stream_qts=1' in state and 'channel_77_pts=9' in state and 'gap_incomplete=true' in state
                invalid_root=tmp_path / 'invalid-multi-state'
                invalid_root.mkdir(mode=0o700)
                assert run_fixture('sequence-seed',invalid_root).returncode == 0
                before=len(observed)
                result=run_fixture('recover-multi-invalid',invalid_root)
                assert result.returncode != 0 and 'fixture rejection confirmed' in result.stderr
                assert len(observed)==before
                state=run_fixture('sequence-inspect',invalid_root).stdout
                assert 'stream_pts=10' in state and 'stream_qts=1' in state and 'gap_incomplete=true' in state
                initial_root=tmp_path / 'initial-failure'
                initial_root.mkdir(mode=0o700)
                before=len(observed)
                failed=run_fixture('fail-initial', initial_root)
                assert failed.returncode == 0, failed.stderr
                assert 'initial failure observed; owner reacquired' in failed.stdout
                assert len(observed)==before
                gap_root=tmp_path / 'gap-state'
                gap_root.mkdir(mode=0o700)
                abrupt_root=tmp_path / 'abrupt-state'
                abrupt_root.mkdir(mode=0o700)
                abrupt=run_fixture('abrupt', abrupt_root)
                assert abrupt.returncode == 17
                restarted=run_fixture('normal', abrupt_root)
                assert restarted.returncode == 0, restarted.stderr
                assert 'gap_incomplete=true' in restarted.stdout, restarted.stdout
                failed_root=tmp_path / 'not-a-directory'
                failed_root.write_text('synthetic')
                failed=run_fixture('gap', failed_root)
                assert failed.returncode != 0
                failed_root.unlink()
                failed_root.mkdir(mode=0o700)
                unknown=run_fixture('normal', failed_root)
                assert 'gap_state=uninitialized' in unknown.stdout, unknown.stdout
                assert run_fixture('gap', gap_root).returncode == 0
                result=run_fixture('normal', gap_root)
                assert result.returncode == 0, result.stderr
                assert 'gap_incomplete=true' in result.stdout, result.stdout
                observed.clear()
                for _ in range(2):
                    result=run_fixture('normal', gap_root)
                    assert result.returncode == 0, result.stderr
                reopened=run_fixture('normal', gap_root)
                assert 'delivery_checkpoint=telegram:123|1:2' in reopened.stdout, reopened.stdout
                observed.pop()
                assert len(observed) == 2
                assert all(path == '/v1/messages' and entry['account_id'] == account
                           and entry['message']['message_id'] == account + '|1:2' for path, entry in observed)
                substitute[0]='wrong-chat'
                rejected=run_fixture('normal', gap_root)
                assert rejected.returncode != 0
                assert 'unconfirmed' in rejected.stderr, rejected.stderr
                for scenario in ('missing-account','wrong-account','missing-message','wrong-message','missing-chat','wrong-chat','malformed','oversized','refused','lost'):
                    substitute[0]=scenario
                    before=len(observed)
                    rejected=run_fixture('next',gap_root)
                    assert rejected.returncode != 0, scenario
                    assert len(observed)==before+1, scenario
                    substitute[0]=None
                    replay=run_fixture('inspect',gap_root)
                    assert 'delivery_checkpoint=telegram:123|1:2' in replay.stdout, (scenario,replay.stdout)
                    assert 'gap_incomplete=true' in replay.stdout
                delivered=run_fixture('next',gap_root)
                assert delivered.returncode == 0, delivered.stderr
                confirmed=run_fixture('inspect',gap_root)
                assert 'delivery_checkpoint=telegram:123|1:3' in confirmed.stdout
                assert 'gap_incomplete=true' in confirmed.stdout
            finally:
                observer.shutdown()
                observer.server_close()
                observer_thread.join()
        process.send_signal(signal.SIGINT)
        process.wait(timeout=10)
        process.stderr.close()
        process = subprocess.Popen([os.environ.get('USERIO_TEST_PYTHON', sys.executable), '-c', startup],
                                   env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        for _ in range(150):
            try:
                status, history = call('/v1/conversations/' + chat, token='synthetic-service')
                break
            except URLError:
                if process.poll() is not None: raise AssertionError(process.stderr.read().decode())
                time.sleep(.02)
        assert status == 200
        assert sum(item['body'] == 'synthetic update' for item in history['messages']) == 1
        if binary:
            status, history = call('/v1/conversations/' + rust_chat, token='synthetic-service')
            assert status == 200
            assert sum(item['message_id'] == account + '|1:2' for item in history['messages']) == 1
            assert sum(item['message_id'] == account + '|1:3' for item in history['messages']) == 1
            assert sum(item['message_id'] == account + '|1:4' for item in history['messages']) == 1
            assert sum(item['message_id'] == account + '|1:51' for item in history['messages']) == 1
            ids=[item['message_id'] for item in history['messages'] if item['message_id'] in {account+'|1:60',account+'|1:61'}]
            assert ids == [account+'|1:60',account+'|1:61']
            ids=[item['message_id'] for item in history['messages'] if item['message_id'] in {account+f'|1:{n}' for n in range(20,24)}]
            assert ids == [account+f'|1:{n}' for n in range(20,24)]
            ids=[item['message_id'] for item in history['messages'] if item['message_id'] in {account+f'|1:{n}' for n in range(30,34)}]
            assert ids == [account+f'|1:{n}' for n in range(30,34)]
            assert not any(item.get('provider_read') for item in history['messages'])
    finally:
        process.send_signal(signal.SIGINT)
        process.wait(timeout=10)
        process.stderr.close()
        store.close()


def test_passive_ingestion_does_not_dispatch_listeners(tmp_path):
    from universal_userio.inbound_connector import ingest
    store = SQLiteUserIOStore(tmp_path / 'store.sqlite')
    service = UserIOService(store, None, None)
    user = store.owner().user_id
    account = 'telegram:123'
    store.register_account(account_id=account, provider='telegram', display_name='fixture',
                           can_read=True, can_reply=False, credential_ref='fixture')
    service.receive(InboxMessage('telegram', '42:1', 'fixture', 'seed', 1, peer_id='42'),
                    route_id='telegram', account_ref=account)
    calls = []
    service.add_inbound_listener(lambda *args: calls.append(args))
    payload = {'route_id': 'telegram', 'account_id': account, 'message': {
        'schema': 'universal.inbox.message.v1', 'source': 'telegram', 'message_id': account + '|42:2',
        'sender': 'fixture', 'peer_id': '42', 'body': 'synthetic'}}
    assert ingest(service, {'user_id': user, 'account_ref': account}, payload, 2)['accepted']
    assert not calls
    assert store._connection.execute('SELECT COUNT(*) FROM workspace_events WHERE message_id=?',
                                     (account + '|42:2',)).fetchone()[0] == 0
    assert store._connection.execute('SELECT COUNT(*) FROM drafts').fetchone()[0] == 0
    assert store._connection.execute('SELECT COUNT(*) FROM conversation_secretary_jobs').fetchone()[0] == 0
    store.close()
