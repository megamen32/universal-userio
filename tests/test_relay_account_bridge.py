"""Fast unit: exact real-origin/HMAC path; expected2s, maximum30s, models0."""
import hashlib
import hmac
import io
import json
import time
from datetime import datetime, timezone

import pytest

from universal_userio.contracts import DeliveryNotSubmittedError, InboxMessage
from universal_userio.messenger import Messenger
from universal_userio.messenger_telegram_mirror import TelegramMirrorProvider
from universal_userio.relay_account_bridge import RelayAccountBridge, DOMAIN, canonical_approval
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


class Response(io.BytesIO):
    def __enter__(self): return self
    def __exit__(self, *_args): self.close()


@pytest.fixture
def case(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "store.sqlite3")
    store.register_account(account_id="telegram:900000103", provider="telegram",
        display_name="owned test", can_read=True, can_reply=True, credential_ref="relay:fixture")
    now = time.time()
    guard = tmp_path / "guard.json"
    guard.write_text(json.dumps({"source": "telegram", "account_ref": "telegram:900000103",
        "peer_id": "8634588930", "issued_at": now-1, "expires_at": now+3600, "purpose": "Pilot9"}))
    token = tmp_path / "token"; token.write_text("fixture-relay-auth")
    sent = []
    health = {"accountId": "900000103", "inboundExclusions": [{"accountId": "900000103",
        "peerId": "8634588930", "purpose": "Pilot9", "expiresAt": datetime.fromtimestamp(now+3600, timezone.utc).isoformat().replace("+00:00", "Z")}],
        "userioBridge": {"active": True,"account_id":"telegram:900000103","peer_id":"8634588930","purpose":"Pilot9",
            "expires_at":datetime.fromtimestamp(now+3600,timezone.utc).isoformat().replace("+00:00","Z")}}
    events = [{"seq": 1,"provider_message_id": "77","sender_id":"8634588930",
        "provider_at":"2026-10-09T20:00:00Z","direction":"incoming","text":"real fixture source"}]
    def opener(request, **_kwargs):
        path = request.full_url.removeprefix("http://relay")
        if path == "/health": result = health
        elif path.startswith("/userio/telegram/events"):
            after=int(path.split("=")[-1]); result={"account_id":"telegram:900000103","peer_id":"8634588930",
                "cursor":after,"events":[x for x in events if x["seq"]>after],"next_cursor":max([after,*[x['seq'] for x in events]])}
        else:
            assert path == "/userio/telegram/reply"
            sent.append(json.loads(request.data)); result={"providerMessageId":"91","duplicate":False}
        return Response(json.dumps(result).encode())
    class Fallback:
        calls=[]; edits=[]
        def send_reply(self, **kwargs): self.calls.append(kwargs);return "qr:unchanged"
        def edit_message(self, **kwargs): self.edits.append(kwargs);return {"ok":True}
    fallback=Fallback()
    bridge=RelayAccountBridge(fallback=fallback,store=store,base_url="http://relay",token_file=str(token),
        approval_key="fixture-userio-service-key",account_id="telegram:900000103",peer_id="8634588930",
        guard_file=str(guard),opener=opener)
    service=UserIOService(store,object(),object(),telegram_outbox=bridge)
    yield store,service,bridge,events,sent,health,guard,fallback
    store.close()


def test_real_projection_import_dedup_and_explicit_source_bound_approval(case):
    store,service,bridge,events,sent,*_=case;uid=store.default_user_id
    first=service.sync_relay_account(user_id=uid);cid=first['conversation_ids'][0]
    assert service.sync_relay_account(user_id=uid)['imported']==0
    draft=service.prepare_manual_message(cid,body="Свежий ответ",request_id='relay-fixture-draft-0001',user_id=uid,notify=False,
        reply_to={'message_id':'77','expected_text':events[0]['text']})
    assert not sent and draft.status=='proposed'
    assert store.draft_reply_origin(draft.id,user_id=uid)['provider_message_id']=='77'
    # Later real incoming must not move the already-created reply's origin.
    events.append({**events[0],"seq":2,"provider_message_id":"78","text":"later source"})
    service.sync_relay_account(user_id=uid)
    approved=service.approve(draft.id,user_id=uid,expected_snapshot={
        'expected_text':draft.body,'expected_chat_id':cid,'expected_attachments':[]})
    assert approved.status=='approved' and ':91:' in approved.receipt
    packet=sent[0];a=packet['approval'];assert a['source_message_id']=='77'
    assert a['body_sha256']==hashlib.sha256(draft.body.encode()).hexdigest()
    assert packet['proof']==hmac.new(b'fixture-userio-service-key',DOMAIN.encode()+canonical_approval(a),hashlib.sha256).hexdigest()
    assert service.approve(draft.id,user_id=uid).receipt==approved.receipt and len(sent)==1


def test_wrong_sender_projection_never_imports_or_advances_cursor(case):
    store,service,bridge,events,sent,*_=case;events[0]['sender_id']='42'
    with pytest.raises(ValueError):service.sync_relay_account(user_id=store.default_user_id)
    assert store.conversations()==[] and not sent


def test_ai_draft_source_does_not_move_during_generation(case):
    store,service,bridge,events,sent,*_=case;uid=store.default_user_id
    cid=service.sync_relay_account(user_id=uid)['conversation_ids'][0]
    class Generator:
        def suggest_with_context(self, **kwargs):
            events.append({**events[0],"seq":2,"provider_message_id":"78","text":"later source"})
            service.sync_relay_account(user_id=uid)
            return ["Ответ на исходное сообщение"]
    service._generator=Generator()
    draft=service.propose_from_conversation(cid,limit=1,user_id=uid)[0]
    assert store.draft_reply_origin(draft.id,user_id=uid)['provider_message_id']=='77'
    record=store.conversation(cid,user_id=uid)['drafts'][0]
    assert record['reply_to']['message_id'].endswith(':77')
    assert record['context_status']=='stale' and not sent


def test_other_account_uses_original_qr_outbox(case):
    store,service,bridge,events,sent,health,guard,fallback=case
    cb=bridge.prepare_reply(chat='other',chat_id='42',account_ref='telegram:900000101',body='x',
        draft_id='old',user_id=store.default_user_id,conversation_id='oldconv')
    assert cb()=='qr:unchanged' and not sent


def test_ordinary_telegram_edit_uses_qr_fallback_but_relay_pair_is_denied(case):
    store,service,bridge,events,sent,health,guard,fallback=case
    kwargs={'chat_id':'42','account_ref':'telegram:900000101','message_id':'telegram:900000101|42:77',
        'expected_text':'before','text':'after'}
    assert bridge.supports_edit(kwargs['account_ref'],kwargs['chat_id'])
    assert bridge.edit_message(**kwargs)=={'ok':True}
    assert fallback.edits==[kwargs]
    bound={**kwargs,'chat_id':bridge.peer_id,'account_ref':bridge.account_id}
    assert not bridge.supports_edit(bound['account_ref'],bound['chat_id'])
    with pytest.raises(DeliveryNotSubmittedError,match='exact relay-bound'):
        bridge.edit_message(**bound)
    assert fallback.edits==[kwargs]


def test_relay_wrapper_exposes_the_attempt_journal_and_provider_history(tmp_path):
    """A wrapped outbox still has to answer a delivery reconciliation."""
    store = SQLiteUserIOStore(tmp_path / 'journal.sqlite3')
    account = 'telegram:900000103'
    store.register_account(account_id=account, provider='telegram', display_name='fixture',
        can_read=True, can_reply=True, credential_ref='telegram-qr:fixture')
    guard = tmp_path / 'guard.json'
    guard.write_text(json.dumps({"source": "telegram", "account_ref": account,
        "peer_id": "8634588930", "issued_at": time.time() - 1, "expires_at": time.time() + 3600,
        "purpose": "Pilot9"}))
    token = tmp_path / 'token'
    token.write_text('fixture-relay-auth')

    class Fallback:
        def __init__(self):
            self.calls = []

        def send_attempt(self, attempt_id):
            self.calls.append(('attempt', attempt_id))
            return {'state': 'sent', 'message_id': '306'}

        def reconcile_history(self, *, account_ref, peer_id, limit=200):
            self.calls.append(('history', account_ref, peer_id, limit))
            return {'mirrored': 3, 'fetched': 3}

    fallback = Fallback()
    bridge = RelayAccountBridge(fallback=fallback, store=store,
        base_url='http://127.0.0.1:30192', token_file=str(token), approval_key='key',
        account_id=account, peer_id='8634588930', guard_file=str(guard))
    assert bridge.send_attempt('draft_1') == {'state': 'sent', 'message_id': '306'}
    assert bridge.reconcile_history(account_ref=account, peer_id='-1003724214344') == {
        'mirrored': 3, 'fetched': 3}
    assert fallback.calls == [('attempt', 'draft_1'),
                               ('history', account, '-1003724214344', 200)]


def test_relay_wrapper_exposes_fallback_reply_and_admin_except_bound_reply_chat(tmp_path):
    store=SQLiteUserIOStore(tmp_path/'capabilities.sqlite3')
    account='telegram:900000103'
    store.register_account(account_id=account,provider='telegram',display_name='fixture',
        can_read=True,can_reply=True,credential_ref='telegram-qr:fixture')
    class Fallback:
        def reply_message(self,**kwargs):return {'ok':True,'kwargs':kwargs}
        def edit_message(self,**kwargs):return {'ok':True}
        def react(self,**kwargs):return {'ok':True}
        def contact_resolution_status(self,account_ref):return {'resolvable':True}
        def telegram_admin_prepare(self,**kwargs):return {'ok':True,'operation':kwargs['operation']}
        def telegram_admin_execute(self,**kwargs):return {'ok':True,'operation':kwargs['operation']}
    fallback=Fallback(); token=tmp_path/'relay-token';token.write_text('fixture')
    bridge=RelayAccountBridge(fallback=fallback,store=store,base_url='http://relay',token_file=str(token),
        approval_key='fixture-key',account_id=account,peer_id='8634588930',guard_file=str(tmp_path/'guard'))
    service=UserIOService(store,object(),object(),telegram_outbox=bridge)
    provider=TelegramMirrorProvider(service,account,store.default_user_id)
    capabilities=Messenger(store,service,store.owner()).capabilities(account)
    assert capabilities['operations']['reply']['supported'] is True
    assert capabilities['telegram_admin']['supported'] is True
    assert provider.supports_action('reply',{'peer_id':'700000001'}) is True
    assert provider.supports_action('reply',{'peer_id':bridge.peer_id}) is False
    assert bridge.reply_message(account_ref=account,chat_id='700000001',message_id='77',
        thread_id='',expected_text='source',text='reply',request_id='reply-request-1234')['ok']
    with pytest.raises(DeliveryNotSubmittedError,match='relay-bound'):
        bridge.reply_message(account_ref=account,chat_id=bridge.peer_id,message_id='77',
            thread_id='',expected_text='source',text='reply',request_id='reply-request-1235')
    assert bridge.telegram_admin_prepare(account_ref=account,operation='group_create',payload={'title':'fixture'})['ok']
    assert bridge.telegram_admin_execute(account_ref=account,operation='group_create',
        payload={'title':'fixture'},request_id='telegram-admin-request-1234')['ok']
    store.close()


def test_bare_draft_id_and_unclaimed_origin_cannot_send(case):
    store,service,bridge,events,sent,*_=case;uid=store.default_user_id
    cid=service.sync_relay_account(user_id=uid)['conversation_ids'][0]
    draft=service.prepare_manual_message(cid,body='x',request_id='relay-fixture-draft-0002',user_id=uid,notify=False)
    with pytest.raises(ValueError):bridge.send_reply(account_ref=bridge.account_id,chat_id=bridge.peer_id,body='x',draft_id=draft.id)
    with pytest.raises(ValueError):bridge.prepare_reply(chat='x',chat_id=bridge.peer_id,account_ref=bridge.account_id,
        body='x',draft_id=draft.id,user_id=uid,conversation_id=cid)
    assert not sent


def test_edited_source_invalidates_approval_before_provider(case):
    store,service,bridge,events,sent,*_=case;uid=store.default_user_id
    cid=service.sync_relay_account(user_id=uid)['conversation_ids'][0]
    draft=service.prepare_manual_message(cid,body='x',request_id='relay-fixture-draft-0003',user_id=uid,notify=False)
    service.receive(InboxMessage(source='telegram',message_id=f'{bridge.peer_id}:77',sender=bridge.peer_id,
        body='edited',received_at=time.time(),peer_id=bridge.peer_id,conversation_kind='direct',edited_at=time.time()),
        route_id='telegram',user_id=uid,account_ref=bridge.account_id)
    with pytest.raises(ValueError):service.approve(draft.id,user_id=uid)
    assert store.draft(draft.id,user_id=uid).status=='proposed' and not sent


@pytest.mark.parametrize('wrong',['identity','expired','other_owner','bridge_expired','bridge_inactive'])
def test_identity_expiry_owner_refuse(case,wrong):
    store,service,bridge,events,sent,health,guard,*_=case;uid=store.default_user_id
    if wrong=='identity':health['accountId']='42'
    elif wrong=='expired':
        rule=json.loads(guard.read_text());rule['expires_at']=time.time()-1;guard.write_text(json.dumps(rule))
    elif wrong=='bridge_expired':health['userioBridge']['expires_at']='2000-01-01T00:00:00Z'
    elif wrong=='bridge_inactive':health['userioBridge']['active']=False
    else:uid='other_owner'
    with pytest.raises((ValueError,PermissionError)):service.sync_relay_account(user_id=uid)
    assert not sent
