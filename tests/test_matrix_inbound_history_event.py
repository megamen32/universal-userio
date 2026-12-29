"""Incoming Matrix receipt -> local history only; synthetic QA, no voice I/O."""
import pytest

from test_matrix_inbound_calls import load,call,QA_CALLER,QA_CALLEE
from universal_userio.store import SQLiteUserIOStore
from universal_userio.service import UserIOService


@pytest.fixture
def scenario(tmp_path):
    module=load()
    store=SQLiteUserIOStore(tmp_path/'synthetic.sqlite')
    service=UserIOService(store,object(),object())
    account='matrix:synthetic-history'
    store.register_account(account_id=account,provider='matrix',display_name='Synthetic QA',
        can_read=True,can_reply=True,credential_ref='connector:synthetic')
    fixture=call(module,caller=QA_CALLER,joined=(QA_CALLEE,QA_CALLER))
    calls=[]; valid=[True]
    class Reader:
        def poll(self,cursor): return [fixture],'next'
    class Vault:
        def load(self,credential_ref,*,user_id,provider):
            assert credential_ref=='connector:synthetic'
            return {'homeserver':'https://fixture.invalid','access_token':'synthetic',
                    'matrix_user_id':QA_CALLEE,'device_id':'synthetic'}
    def answer(request):
        calls.append(request['call']['engine_call_id'])
        return {'type':'receipt','state':'answered','text':'synthetic','callId':calls[-1],
                 'turns':1,'cleanup_acknowledged':True,'local_speech_acknowledged':valid[0]}
    root=tmp_path/'calls'
    def worker():
        return module.MatrixInboundCallWorker(service,allowed_accounts=(QA_CALLEE,),
            rtc_auth_url='https://fixture.invalid',call_root=root,
            reader_factory=lambda *_:Reader(),answers=answer,vault=Vault())
    def rows():
        return [dict(row) for row in store._connection.execute(
            "SELECT m.message_id,m.sender,m.direction,m.body,c.source,c.account_ref,c.peer_id "
            "FROM messages m JOIN conversations c ON m.conversation_id=c.id").fetchall()]
    yield module,store,service,account,fixture,calls,valid,root,worker,rows
    store.close()


def test_verified_incoming_receipt_projects_exactly_one_local_event(scenario):
    mod,store,service,account,call_,calls,valid,root,worker,rows=scenario
    w=worker()
    assert w.poll_once()==1
    receipt=mod.load_receipt(root,call_.receipt_id(account))
    assert receipt['status']=='sent' and receipt['answered'] is True
    assert receipt['engine_call_id']==calls[0] and receipt['direction']=='incoming'
    assert w.poll_once()==0 and worker().poll_once()==0 and len(calls)==1
    event=rows()
    assert len(event)==1
    assert event[0]=={'message_id':'matrixcall-'+receipt['call_id']+'-answered',
        'sender':receipt['engine_call_id'],'direction':'system',
        'body':'Входящий звонок принят через Matrix','source':account,
        'account_ref':account,'peer_id':call_.room_id}
    assert mod.load_receipt(root,call_.receipt_id(account))['history_event_written'] is True


def test_verified_receipt_recovers_after_history_projection_failure(scenario,monkeypatch):
    mod,store,service,account,call_,calls,valid,root,worker,rows=scenario
    original=service.receive
    def fail(*a,**kw):
        raise RuntimeError('synthetic local insertion failure')
    monkeypatch.setattr(service,'receive',fail)
    assert worker().poll_once()==1 and len(calls)==1 and rows()==[]
    receipt=mod.load_receipt(root,call_.receipt_id(account))
    assert receipt['status']=='sent' and receipt['answered'] is True
    monkeypatch.setattr(service,'receive',original)
    assert worker().poll_once()==0
    assert len(rows())==1 and len(calls)==1
    assert worker().poll_once()==0 and len(rows())==1 and len(calls)==1


def test_unverified_receipt_never_projects_or_reanswers(scenario):
    mod,store,service,account,call_,calls,valid,root,worker,rows=scenario
    valid[0]=False
    assert worker().poll_once()==0 and len(calls)==1
    assert worker().poll_once()==0 and len(calls)==1 and rows()==[]


@pytest.mark.parametrize('bad', ['foreign_account','foreign_engine','foreign_room','foreign_owner','old_receipt'])
def test_unowned_or_pre_migration_receipt_never_projects(scenario,monkeypatch,bad):
    mod,store,service,account,call_,calls,valid,root,worker,rows=scenario
    real_receive=service.receive
    def fail(*a,**kw): raise RuntimeError('synthetic local insertion failure')
    monkeypatch.setattr(service,'receive',fail)
    assert worker().poll_once()==1 and rows()==[]
    receipt_id=call_.receipt_id(account)
    record=mod.load_receipt(root,receipt_id)
    if bad=='foreign_account':
        record['account_ref']='matrix:foreign'
    elif bad=='foreign_engine':
        record['engine_call_id']='11111111-1111-4111-8111-111111111111'
    elif bad=='foreign_room':
        record['room_id']='!foreign:fixture.invalid'
    elif bad=='foreign_owner':
        record['user_id']='foreign'
    else:
        record.pop('history_event_at',None)
    mod.write_receipt(root,receipt_id,record)
    monkeypatch.setattr(service,'receive',real_receive)
    assert worker().poll_once()==0 and len(calls)==1 and rows()==[]


def test_commit_before_projection_marker_is_idempotent(scenario,monkeypatch):
    mod,store,service,account,call_,calls,valid,root,worker,rows=scenario
    original=service.receive
    def commit_then_fail(*a,**kw):
        original(*a,**kw)
        raise RuntimeError('synthetic crash after local insert')
    monkeypatch.setattr(service,'receive',commit_then_fail)
    assert worker().poll_once()==1 and len(calls)==1 and len(rows())==1
    old=mod.load_receipt(root,call_.receipt_id(account))
    assert old.get('history_event_written') is not True
    monkeypatch.setattr(service,'receive',original)
    assert worker().poll_once()==0 and len(calls)==1 and len(rows())==1
    new=mod.load_receipt(root,call_.receipt_id(account))
    assert new['history_event_written'] is True
    assert new['history_event_at']==old['history_event_at']
