import hashlib
from types import SimpleNamespace
from universal_userio.messenger_telegram_mirror import TelegramMirrorProvider

ACCOUNT = 'telegram:42'
PEER = '123'
USER = 'owner'
ACTION = 'fixture-action'
TEXT = 'different body'
HASH = hashlib.sha256(TEXT.encode()).hexdigest()

def envelope(action='reply'):
    return dict(account_ref=ACCOUNT,user_id=USER,peer_id=PEER,action=action,
                action_id=ACTION,source_provider_message_id='77',thread_id='9',
                payload={'text':TEXT,'expected_text':'old'})

def test_exact_reply_attempt_recovers_lost_response():
    calls = []
    result = dict(state='sent',attempt_id=ACTION,account_id=ACCOUNT,peer_id=PEER,
                  kind='reply',message_id='78',date=123,reply_to_id='77',thread_id='9',
                  body_sha256=HASH,slot='s')
    def send_attempt(action):
        calls.append(action)
        return result
    provider = TelegramMirrorProvider(SimpleNamespace(telegram_outbox=SimpleNamespace(
        send_attempt=send_attempt)),ACCOUNT,USER)
    env = envelope()
    assert provider.supports_mutation_readback(env)
    receipt = provider.readback_mutation(env,None)
    assert receipt['provider_message_id']=='78' and receipt['text']==TEXT
    assert receipt['reply_to_provider_message_id']=='77' and receipt['provider_thread_id']=='9'
    assert calls == [ACTION]
    for key, bad in {'state':'pending','attempt_id':'other','account_id':'telegram:43',
                     'peer_id':'124','kind':'send','message_id':'0','date':0,
                     'reply_to_id':'79','thread_id':'10','body_sha256':'wrong'}.items():
        old = result[key]; result[key] = bad
        assert provider.readback_mutation(env,None) is None
        result[key] = old

def test_edit_recovers_exact_fresh_native_message_not_another_message():
    calls=[]
    result = dict(account_id=ACCOUNT,peer_id=PEER,provider_read_acknowledged=False,
                  message_ids=[77],message_evidence=[dict(message_id=77,body_sha256=HASH,
                    outgoing=True,edited=True,date=123)])
    def reconcile_history(**kwargs):
        calls.append(kwargs); return result
    provider=TelegramMirrorProvider(SimpleNamespace(telegram_outbox=SimpleNamespace(
        reconcile_history=reconcile_history)),ACCOUNT,USER)
    env=envelope('edit')
    assert provider.supports_mutation_readback(env)
    receipt=provider.readback_mutation(env,None)
    assert receipt['provider_message_id']=='77'
    assert calls == [dict(account_ref=ACCOUNT,peer_id=PEER,limit=1,before_id=78)]
    for key,bad in {'account_id':'telegram:43','peer_id':'456',
                    'provider_read_acknowledged':True,'message_ids':[76]}.items():
        old=result[key];result[key]=bad
        assert provider.readback_mutation(env,None) is None
        result[key]=old
    for key,bad in {'message_id':76,'body_sha256':'wrong','outgoing':False,'edited':False}.items():
        row=result['message_evidence'][0];old=row[key];row[key]=bad
        assert provider.readback_mutation(env,None) is None
        row[key]=old

def test_reaction_recovery_checks_exact_account_peer_message_and_own_selection():
    calls=[]
    result=dict(account_id=ACCOUNT,peer_id=PEER,message_id='77',ok=True,
                provider_readback_verified=True,own_reactions=['👍'])
    def read_reaction(**kwargs):
        calls.append(kwargs);return result
    provider=TelegramMirrorProvider(SimpleNamespace(telegram_outbox=SimpleNamespace(
        read_reaction=read_reaction)),ACCOUNT,USER)
    env=envelope('react');env['payload']={'emoji':'👍'}
    assert provider.supports_mutation_readback(env)
    receipt=provider.readback_mutation(env,None)
    assert receipt['provider_message_id']=='77'
    assert calls==[dict(account_ref=ACCOUNT,peer_id=PEER,message_id='77',emoji='👍')]
    for key,bad in {'account_id':'telegram:43','peer_id':'456','message_id':'78',
                    'provider_readback_verified':False,'own_reactions':['❤️'],'ok':False}.items():
        old=result[key];result[key]=bad
        assert provider.readback_mutation(env,None) is None
        result[key]=old
    env['payload']['emoji']=''
    assert provider.readback_mutation(env,None) is None
    result['own_reactions']=[]
    assert provider.readback_mutation(env,None)['provider_message_id']=='77'
