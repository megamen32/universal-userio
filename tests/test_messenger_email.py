"""Focused integration: actual RFC identity, mail scope, unknown no-replay (5s/30s)."""
from email import message_from_string
from email.header import decode_header, make_header
from types import SimpleNamespace
import pytest

from universal_userio.adapters import HimalayaGmailOutbox
from universal_userio.contracts import InboxMessage
from universal_userio.messenger import Messenger
from universal_userio.messenger_email import GmailMessengerProvider
from universal_userio.personal_tokens import PersonalTokens
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


def setup_mail(tmp_path, *, fail=False):
    store=SQLiteUserIOStore(tmp_path/'mail.db');calls=[]
    def run(argv, **kwargs):
        calls.append((argv,kwargs.get('input')))
        if fail:raise TimeoutError('unknown provider state')
        return SimpleNamespace(returncode=0,stdout='',stderr='')
    outbox=HimalayaGmailOutbox(runner=run)
    service=UserIOService(store,None,None,gmail_outbox=outbox)
    for ref,alias,address in [('gmail-care','care','care@example.test'),('gmail-owner','gmail','owner@example.test')]:
        store.register_account(account_id=ref,provider='gmail',display_name=address,can_read=True,
            can_reply=True,credential_ref='himalaya:'+alias)
        service.messenger_providers[ref]=GmailMessengerProvider(service,
            next(a for a in store.accounts() if a['id']==ref),store.default_user_id)
    cid,_=service.receive(InboxMessage('gmail:care','question@example.test','owner@example.test',
        'Почтовый аккаунт: care@example.test\nТема: Связь аккаунтов\n\nВспомни секретный маркер',1),
        route_id='gmail-read-only',account_ref='care')
    return store,service,Messenger(store,service,store.owner()),cid,calls


def test_stored_mail_source_history_and_exact_rfc_reply(tmp_path):
    store,service,api,cid,calls=setup_mail(tmp_path)
    cap=api.capabilities('gmail-care')
    assert cap['provider_status']=='configured' and cap['history_mode']=='stored'
    assert cap['operations']['reply']['allowed']
    assert all(not cap['operations'][op]['supported'] for op in ('edit','react','typing','sticker'))
    source=api.resolve('gmail-care','owner@example.test','question@example.test')
    assert source['mode']=='stored' and source['fresh'] is False
    assert source['message']['source']['account_ref']=='gmail-care'
    assert source['message']['source']['channel']=='gmail'
    assert source['message']['author']['id']=='owner@example.test'
    action=api.propose('gmail-care',cid,'question@example.test','reply',{'text':'Ответ с маркером'},'mail-new-intent-20261013')
    sent=api.approve(action['id'],action['hash'],True)
    assert sent['status']=='accepted' and sent['receipt']['delivery_status']=='smtp_accepted'
    wire=message_from_string(calls[0][1])
    assert wire['From']=='care@example.test' and wire['To']=='owner@example.test'
    assert wire['In-Reply-To']=='<question@example.test>'
    assert str(make_header(decode_header(wire['Subject'])))=='Re: Связь аккаунтов'
    assert wire['Message-ID'].strip('<>')==sent['receipt']['provider_message_id']
    assert 'Ответ с маркером' in wire.get_payload(decode=True).decode()
    assert api.approve(action['id'],action['hash'],True)['receipt']==sent['receipt']
    # A native read-only folder lookup may precede the exact Sent append.
    assert calls[0][0][-2:]==['message','send']
    appends=[item for item in calls if item[0][-4:]==['message','add','--mailbox','sent']]
    assert len(appends)==1
    assert appends[0][1]==calls[0][1]
    assert sent['receipt']['sent_copy']['saved']=='true'
    history=api.history('gmail-care',cid)
    outgoing=history['messages'][-1]
    assert outgoing['author']['id']=='care@example.test' and outgoing['source']['direction']=='outgoing'
    assert outgoing['source']['reply_to_provider_message_id']=='question@example.test'


def test_unknown_mail_is_not_replayed(tmp_path):
    import json
    from universal_userio.delivery_receipt import read_receipt

    store,service,api,cid,calls=setup_mail(tmp_path,fail=True)
    action=api.propose('gmail-care',cid,'question@example.test','reply',{'text':'Ответ'},'mail-unknown-20261013')

    def assert_pending(outcome):
        assert outcome['id']==action['id']
        assert outcome['status']=='sending' and outcome['reconciliation']=='pending'
        assert outcome['receipt'] is None and outcome['pending_receipt'] is None
        assert sum(argv[-2:]==['message','send'] for argv,_ in calls)==1
        assert not any('add' in argv for argv,_ in calls)

    # The first SMTP command lost its ACK; even a read timeout does not turn
    # ignorance into rejection. Reapproval only requests readback of that ID.
    assert_pending(api.approve(action['id'],action['hash'],True))
    assert_pending(api.get(action['id']))
    assert_pending(api.approve(action['id'],action['hash'],True))
    original=next(raw for argv,raw in calls if argv[-2:]==['message','send'])
    mode='absent'

    def read_only_sent(argv, **kwargs):
        calls.append((list(argv),kwargs.get('input')))
        assert not ('send' in argv or 'add' in argv)
        assert argv[argv.index('--account')+1]=='care'
        if argv[-3:]==['mailbox','list','--json']:
            return SimpleNamespace(returncode=0,stdout=json.dumps([{'name':'[Gmail]/Sent Mail'}]),stderr='')
        if 'envelope' in argv and 'search' in argv:
            ids=[] if mode=='absent' else [{'id':'123'},{'id':'124'}] if mode=='duplicate' else [{'id':'123'}]
            return SimpleNamespace(returncode=0,stdout=json.dumps(ids),stderr='')
        assert 'message' in argv and 'read' in argv and '--raw' in argv
        raw=original
        if mode=='wrong_header':
            wrong=message_from_string(original)
            wrong.replace_header('In-Reply-To','<different@example.test>')
            raw=wrong.as_string()
        return SimpleNamespace(returncode=0,stdout=raw,stderr='')

    service.gmail_outbox._runner=read_only_sent
    # A fresh API object sees the durable pending action, not a new draft.
    api=Messenger(store,service,store.owner())
    assert_pending(api.action_status(action['id']))
    mode='wrong_header'
    assert_pending(api.action_status(action['id']))
    mode='duplicate'
    assert_pending(api.action_status(action['id']))
    mode='exact'
    recovered=api.action_status(action['id'])
    assert recovered['status']=='accepted' and recovered['reconciliation']=='verified'
    receipt=recovered['receipt']
    assert receipt['provider_message_id']==message_from_string(original)['Message-ID'].strip('<>')
    assert receipt['account_ref']=='gmail-care' and receipt['peer_id']=='owner@example.test'
    assert receipt['delivery_status']=='smtp_accepted'
    assert read_receipt(receipt['receipt'])['delivery_confirmed'] is False
    assert receipt['sent_copy']['saved']=='true'
    before=len(calls)
    assert api.approve(action['id'],action['hash'],True)['receipt']==receipt
    assert api.action_status(action['id'])['receipt']==receipt
    assert len(calls)==before
    assert sum(argv[-2:]==['message','send'] for argv,_ in calls)==1
    assert not any('add' in argv for argv,_ in calls)


def test_new_only_mail_events_survive_alias_binding(tmp_path):
    store,service,api,cid,_=setup_mail(tmp_path)
    head=api.events('gmail-care')['head'];assert head>0
    store.set_conversation_account(cid,'gmail-care')
    assert api.events('gmail-care',after=head)['events']==[]
    service.receive(InboxMessage('gmail:care','fresh@example.test','owner@example.test','Новый вопрос',2,
        peer_id='owner@example.test',conversation_kind='direct',provider_thread_id='fresh@example.test'),
        route_id='gmail-read-only',account_ref='gmail-care')
    events=api.events('gmail-care',after=head)['events']
    assert len(events)==1 and events[0]['message']['source']['provider_message_id']=='fresh@example.test'
    assert events[0]['message']['source']['thread_id']=='fresh@example.test'


def test_mail_tokens_are_account_scoped_and_readonly_stays_readonly(tmp_path):
    store,service,api,cid,_=setup_mail(tmp_path)
    manager=PersonalTokens(store)
    value=manager.create(store.default_user_id,'mail sender',scope='messenger_actions',account_refs=['gmail-care'])
    principal=store.authenticate_token(value['token'])
    scoped=Messenger(store,service,principal)
    assert scoped.capabilities('gmail-care')['operations']['reply']['allowed']
    with pytest.raises(PermissionError):scoped.capabilities('gmail-owner')
    ro=manager.create(store.default_user_id,'mail readonly',scope='read_only')
    readonly=Messenger(store,service,store.authenticate_token(ro['token']))
    assert readonly.capabilities('gmail-care')['operations']['reply']['reason']=='read_only_token'
    with pytest.raises(KeyError):api.resolve('gmail-owner','owner@example.test','question@example.test')
    with pytest.raises(ValueError):api.resolve('gmail-care','different@example.test','question@example.test')


def test_lost_smtp_ack_recovers_exact_native_sent_copy_without_replay(tmp_path):
    import json
    from universal_userio.delivery_receipt import read_receipt

    _,service,api,cid,_=setup_mail(tmp_path)
    provider=service.messenger_providers['gmail-care']
    calls=[]
    sent=[]
    def runner(argv, **kwargs):
        calls.append(list(argv))
        if argv[-2:]==['message','send']:
            sent.append(kwargs['input'])
            raise TimeoutError('simulated dropped SMTP ACK')
        if argv[-3:]==['mailbox','list','--json']:
            return SimpleNamespace(returncode=0,stdout=json.dumps([{'name':'[Gmail]/Sent Mail'}]),stderr='')
        if 'envelope' in argv and 'search' in argv:
            return SimpleNamespace(returncode=0,stdout=json.dumps([{'id':'123'}]),stderr='')
        assert 'message' in argv and 'read' in argv and '--raw' in argv
        return SimpleNamespace(returncode=0,stdout=sent[0],stderr='')
    service.gmail_outbox._runner=runner
    action=api.propose('gmail-care',cid,'question@example.test','reply',{'text':'Ответ'},'mail-readback-20261229')
    envelope=action['envelope']
    assert provider.supports_mutation_readback(envelope)
    with pytest.raises(RuntimeError,match='delivery did not complete'):
        provider.execute(envelope)
    result=provider.readback_mutation(envelope,None)
    assert result['provider_message_id']==service.gmail_outbox.outgoing_message_id('care',envelope['action_id'])
    assert result['account_ref']=='gmail-care' and result['peer_id']=='owner@example.test'
    assert result['delivery_status']=='smtp_accepted'
    assert read_receipt(result['receipt'])['delivery_confirmed'] is False
    assert result['sent_copy']['saved']=='true'
    assert sum(argv[-2:]==['message','send'] for argv in calls)==1
    assert not any('add' in argv for argv in calls)
    before=len(calls)
    assert provider.readback_mutation({**envelope,'account_ref':'gmail-owner'},None) is None
    assert len(calls)==before


def test_smtp_ack_identity_validation_and_empty_sent_lookup(tmp_path):
    import json
    _,service,api,cid,_=setup_mail(tmp_path)
    provider=service.messenger_providers['gmail-care']
    action=api.propose('gmail-care',cid,'question@example.test','reply',{'text':'Ответ'},'mail-acceptance-20261229')
    envelope=action['envelope']
    accepted=provider.execute(envelope)
    assert provider.authoritative_mutation_ack(envelope,accepted)
    for field,value in [('account_ref','gmail-owner'),('peer_id','other@example.test'),
                        ('provider_message_id','different@userio.local'),('delivery_status','delivered'),
                        ('receipt','bad-receipt'),('sent_copy',{})]:
        assert not provider.authoritative_mutation_ack(envelope,{**accepted,field:value})

    reads=[]
    def empty_sent(argv, **kwargs):
        reads.append(list(argv))
        assert not ('send' in argv or 'add' in argv)
        rows=[{'name':'[Gmail]/Sent Mail'}] if 'mailbox' in argv and 'list' in argv else []
        return SimpleNamespace(returncode=0,stdout=json.dumps(rows),stderr='')
    service.gmail_outbox._runner=empty_sent
    assert provider.readback_mutation(envelope,None) is None
    assert provider.readback_mutation(envelope,accepted) is None
    assert provider.authoritative_mutation_ack(envelope,accepted)
    service.gmail_outbox._binary=''
    assert not provider.supports_mutation_readback(envelope)
