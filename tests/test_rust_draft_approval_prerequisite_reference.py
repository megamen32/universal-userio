"""Exact legacy explicit MCP approval preflight; stop before any actual claim.

No provider, record mutation, credential, send or new permission.
"""
from threading import RLock
from types import SimpleNamespace
import pytest
from universal_userio.contracts import ReplyDraft
from universal_userio.mcp_dispatch import UserIOToolDispatcher
from universal_userio.service import UserIOService, DeliveryUnavailableError
from universal_userio.store import SQLiteUserIOStore

OWNER="fictional-owner"
SNAPSHOT=dict(expected_text="reviewed",expected_chat_id="chat",expected_attachments=[])
ARGS=dict(draft_id=" draft ",confirm=True,**SNAPSHOT)


class StopBeforeEffect(Exception):
    pass


def test_actual_mcp_order_and_snapshot_no_approval():
    calls=[]
    def draft(id, *, user_id):
        calls.append(("draft",id,user_id))
        if id=="foreign": raise KeyError("draft not found")
        return ReplyDraft(id,"chat","reviewed","proposed")
    def approve(id, *, user_id, expected_snapshot):
        assert (id,user_id,expected_snapshot)==("draft",OWNER,SNAPSHOT)
        calls.append(("stop_before_effect",))
        raise StopBeforeEffect
    dispatcher=SimpleNamespace(_store=SimpleNamespace(draft=draft),
        _service=SimpleNamespace(approve=approve),_required=UserIOToolDispatcher._required,
        _snapshot=UserIOToolDispatcher._snapshot)
    def run(args):return UserIOToolDispatcher._approve(dispatcher,args,SimpleNamespace(user_id=OWNER))
    assert run({"media":None})["error"]=="use_messages_prepare_and_schedule" and not calls
    assert run({"confirm":1})["error"]=="exact_confirmation_required" and not calls
    with pytest.raises(KeyError,match="draft not found"):run({"confirm":True,"draft_id":"foreign"})
    assert calls==[("draft","foreign",OWNER)]
    assert run({"confirm":True,"draft_id":"draft"})=={"ok":False,"error":"complete_draft_snapshot_required",
        "detail":"expected_text, expected_chat_id and expected_attachments are all required"}
    with pytest.raises(StopBeforeEffect):run(ARGS)
    assert calls[-1]==("stop_before_effect",)


@pytest.mark.parametrize("enabled,status,expected",[
    (False,"proposed","delivery_unavailable"),
    (True,"sending","delivery_outcome_unknown"),
    (True,"delivery_unknown","delivery_outcome_unknown"),
])
def test_actual_service_refusal_precedes_claim(enabled,status,expected):
    calls=[]
    def draft(id,*,user_id):
        calls.append("draft")
        return ReplyDraft(id,"chat","reviewed",status)
    def no_claim(*args,**kwargs):raise AssertionError("claim must not run")
    store=SimpleNamespace(_user=lambda u:u,send_enabled=lambda **kw:enabled,draft=draft,claim_draft_send=no_claim)
    with pytest.raises(DeliveryUnavailableError) as err:
        UserIOService.approve(SimpleNamespace(_store=store),"draft",user_id=OWNER,expected_snapshot=SNAPSHOT)
    assert err.value.code==expected
    assert calls==(["draft"] if enabled else [])


class NoWriteConnection:
    """Only records legacy SQL decisions; UPDATE stops before any effect."""
    def __init__(self,*,scheduled=None,coordinated=False):
        self.scheduled=scheduled;self.coordinated=coordinated;self.calls=[]
    def __enter__(self):return self
    def __exit__(self,*args):return False
    def execute(self,sql,args=()):
        sql=" ".join(sql.split())
        self.calls.append(sql)
        if sql=="BEGIN IMMEDIATE":return SimpleNamespace()
        if sql.startswith("SELECT schedule_date"):return SimpleNamespace(fetchone=lambda:(self.scheduled,))
        if sql.startswith("SELECT 1 FROM draft_reply_origins"):
            return SimpleNamespace(fetchone=lambda:(1,) if self.coordinated else None)
        if sql.startswith("UPDATE drafts SET status='sending'"):raise StopBeforeEffect
        raise AssertionError("unexpected legacy SQL")


@pytest.mark.parametrize("status,snapshot,scheduled,coordinated,expected",[
    ("proposed",SNAPSHOT,None,False,StopBeforeEffect),
    ("proposed",SNAPSHOT,None,True,PermissionError),
    ("proposed",{**SNAPSHOT,"expected_text":"changed"},None,False,ValueError),
    ("approved",SNAPSHOT,"existing",False,ValueError),
    ("rejected",SNAPSHOT,None,False,ValueError),
    ("approved",SNAPSHOT,None,True,None),
])
def test_actual_claim_precondition_order_without_db_effect(status,snapshot,scheduled,coordinated,expected):
    connection=NoWriteConnection(scheduled=scheduled,coordinated=coordinated)
    events=[]
    store=SimpleNamespace(_lock=RLock(),_connection=connection,
        expire_proposed_drafts=lambda **kw:events.append(("expiry",kw)),
        draft=lambda id,**kw:ReplyDraft(id,"chat","reviewed",status),
        draft_attachment_snapshot=lambda *a,**kw:[],
        _table_exists=lambda name:name=="question_coordination")
    invoke=lambda:SQLiteUserIOStore.claim_draft_send(store,"draft",user_id=OWNER,expected_snapshot=snapshot)
    if expected is None:
        assert invoke().status=="approved"
        assert not any("UPDATE drafts" in sql for sql in connection.calls)
        assert not any("question_coordination" in sql for sql in connection.calls)
    else:
        with pytest.raises(expected):invoke()
        assert any("UPDATE drafts" in sql for sql in connection.calls)==(expected is StopBeforeEffect)
    assert events==[("expiry",{"user_id":OWNER})]
