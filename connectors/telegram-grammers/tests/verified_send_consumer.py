"""Public approved reply against disposable verified and synthetic owners only."""
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import tempfile

from universal_userio.contracts import InboxMessage
from universal_userio.connector_contract import ConnectorRegistry, HttpConnector
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

def existing_listener():
    db = Path(os.environ['USERIO_FIXTURE_DB'])
    store = SQLiteUserIOStore(db)
    service = UserIOService(store, None, None)
    user = store.owner().user_id
    account, peer = 'telegram:123', '-1000000000042'
    store.register_account(account_id=account, provider='telegram', display_name='fixture',
                           can_read=True, can_reply=True, credential_ref='unused')
    chat, _ = service.receive(InboxMessage('telegram', peer+':1', 'fixture', 'question', 1,
        peer_id=peer), route_id='telegram', account_ref=account)
    connector = HttpConnector('http://'+os.environ['USERIO_FIXTURE_ADDRESS'], token='fixture-token')
    service.connector_registry = ConnectorRegistry({(user,account):[connector]})
    surface = UserIOMcpSurface(store, service)
    prepared = surface.dispatch('userio.messages.prepare', {'conversation_id':chat,
        'text':'synthetic reply', 'request_id':'verified-send-consumer-001'})
    assert prepared.get('ok'), prepared
    args = {'draft_id':prepared['draft_id'], 'confirm':True,'expected_text':'synthetic reply',
            'expected_chat_id':chat,'expected_attachments':[]}
    stale=surface.dispatch('userio.messages.send', {**args,'expected_text':'stale'})
    denied=surface.dispatch('userio.messages.send', {**args,'confirm':False})
    foreign=surface.dispatch('userio.messages.send', {**args,'expected_chat_id':'foreign'})
    assert not stale.get('sent') and not denied.get('sent') and not foreign.get('sent'), (stale,denied,foreign)
    result = surface.dispatch('userio.messages.send', args)
    assert result.get('sent'), result
    repeated = surface.dispatch('userio.messages.send', args)
    assert repeated.get('sent'), repeated
    print(json.dumps({'public_send':'sent','duplicate':'sent','stale':stale.get('error'),
                      'denied':denied.get('error'),'foreign':foreign.get('error')}), flush=True)
    store.close()

def lost_listener():
    root = Path(os.environ['USERIO_FIXTURE_ROOT'])
    store = SQLiteUserIOStore(root/'public.sqlite')
    service = UserIOService(store, None, None)
    user, account, peer = store.owner().user_id, 'telegram:123', '-1000000000042'
    phase = os.environ['USERIO_FIXTURE_PHASE']
    if phase == 'first':
        store.register_account(account_id=account, provider='telegram', display_name='fixture',
                               can_read=True, can_reply=True, credential_ref='unused')
        chat, _ = service.receive(InboxMessage('telegram', peer+':1', 'fixture', 'question', 1,
            peer_id=peer), route_id='telegram', account_ref=account)
    else:
        chat = (root/'chat').read_text()
    connector = HttpConnector('http://'+os.environ['USERIO_FIXTURE_ADDRESS'], token='fixture-token')
    service.connector_registry = ConnectorRegistry({(user,account):[connector]})
    surface = UserIOMcpSurface(store, service)
    if phase == 'first':
        prepared = surface.dispatch('userio.messages.prepare', {'conversation_id':chat,
            'text':'synthetic reply', 'request_id':'lost-receipt-consumer-001'})
        assert prepared.get('ok'), prepared
        (root/'draft').write_text(prepared['draft_id'])
        (root/'chat').write_text(chat)
    draft = (root/'draft').read_text()
    result = surface.dispatch('userio.messages.send', {'draft_id':draft, 'confirm':True,
        'expected_text':'synthetic reply','expected_chat_id':chat,'expected_attachments':[]})
    assert not result.get('sent'), result
    if phase == 'first':
        assert result.get('error') == 'unknown', result
    else:
        assert result.get('code') == 'delivery_outcome_unknown' and result.get('retry_allowed') is False, result
    print(json.dumps({'phase':phase,'result':result}),flush=True)
    store.close()



def exercise(mode):
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        db, token, effects = root/'store.sqlite', root/'token', root/'effects'
        token.write_text('synthetic-token')
        store = SQLiteUserIOStore(db)
        service = UserIOService(store, None, None)
        user, account, peer = store.owner().user_id, 'telegram:123', '-1000000000042'
        store.register_account(account_id=account, provider='telegram', display_name='fixture',
                               can_read=True, can_reply=True, credential_ref='unused')
        chat, _ = service.receive(InboxMessage('telegram', peer+':1', 'fixture', 'question', 1,
            peer_id=peer), route_id='telegram', account_ref=account)
        env = dict(os.environ, USERIO_CONNECTOR_DB=str(db), USERIO_CONNECTOR_USER=user,
            USERIO_CONNECTOR_ACCOUNT=account, USERIO_CONNECTOR_TOKEN_FILE=str(token),
            USERIO_CONNECTOR_ADDR='127.0.0.1:0', USERIO_CONNECTOR_REACT_JOURNAL_DIR=directory,
            USERIO_TEST_DRAFT='1', USERIO_TEST_DRAFT_EFFECTS=str(effects))
        if mode == 'verified':
            env['USERIO_TEST_VERIFIED_SEND'] = '1'
        process = None
        def start(extra=None):
            child = subprocess.Popen([os.environ['TELEGRAM_VERIFIED_FIXTURE_BINARY']],
                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env={**env, **(extra or {})})
            address = child.stdout.readline().strip()
            if not address:
                raise RuntimeError(child.stderr.read())
            if mode == 'verified':
                import select
                if not select.select([child.stdout], [], [], 2)[0]:
                    child.terminate(); child.wait(timeout=5)
                    raise AssertionError('verified Client fixture marker missing; refusing synthetic fallback')
                marker = child.stdout.readline().strip()
                assert marker == 'fixture_owner=verified_client', f'verified Client fixture missing: {marker!r}'
            return child, HttpConnector('http://'+address, token='synthetic-token', timeout=3)
        def attach(connector):
            service.connector_registry = ConnectorRegistry({(user, account): [connector]})
            return UserIOMcpSurface(store, service)
        def count():
            return effects.read_text().splitlines() if effects.exists() else []
        try:
            process, connector = start()
            surface = attach(connector)
            prepared = surface.dispatch('userio.messages.prepare', {'conversation_id':chat,
                'text':'synthetic reply', 'request_id':'verified-send-preparation-1'})
            assert prepared.get('ok'), prepared
            draft = prepared['draft_id']
            args = {'draft_id':draft, 'confirm':True, 'expected_text':'synthetic reply',
                    'expected_chat_id':chat, 'expected_attachments':[]}
            assert not surface.dispatch('userio.messages.send', {**args, 'expected_text':'stale'})['ok']
            assert not surface.dispatch('userio.messages.send', {**args, 'confirm':False})['ok']
            assert count() == []
            sent = surface.dispatch('userio.messages.send', args)
            assert sent.get('sent'), sent
            assert count() == ['effect']
            assert surface.dispatch('userio.messages.send', args).get('sent')
            assert count() == ['effect']
            with sqlite3.connect(db) as conn:
                generation = conn.execute('SELECT delivery_attempt_generation FROM drafts WHERE id=?',(draft,)).fetchone()[0]
                conn.execute("INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at,delivery_state,delivery_attempt_generation) VALUES(?,?,?,?,?,?,?,?)",
                             (user,'draft_lost',chat,'synthetic reply','sending',0,'claimed',1))
            request = {'version':1,'request_id':'draft_lost:1','account_ref':account,'operation':'reply',
                'input':{'kind':'draft','conversation_id':chat,'peer_ref':peer,'text':'synthetic reply','reply_to':None,'attachments':[]}}
            process.terminate(); process.wait(timeout=5)
            process, connector = start({'USERIO_TEST_DRAFT_EXIT':'after'})
            try:
                connector.execute(request)
            except Exception:
                pass
            assert process.wait(timeout=5) == 74
            assert count() == ['effect','effect']
            process, connector = start()
            result = connector.execute(request)
            assert not result['ok'] and result['error']['code'] == 'unknown', result
            assert count() == ['effect','effect']
            print(json.dumps({'mode':mode,'approved':'sent_once','stale_and_denied':'no_effect',
                              'lost_receipt':'unknown_no_replay','generation':generation}))
        finally:
            if process and process.poll() is None:
                process.terminate(); process.wait(timeout=5)
            store.close()


if __name__ == '__main__':
    if os.environ.get('USERIO_FIXTURE_PHASE'):
        lost_listener()
    elif os.environ.get('USERIO_FIXTURE_ADDRESS'):
        existing_listener()
    else:
        exercise(os.environ.get('USERIO_SEND_TEST_MODE', 'synthetic'))
