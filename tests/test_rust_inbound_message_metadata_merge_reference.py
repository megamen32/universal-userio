import ast
from pathlib import Path
from types import SimpleNamespace
import pytest

LEGACY = Path(__file__).resolve().parents[1] / "src/universal_userio/store.py"


def merge_observed(previous, **changes):
    ingest = next(n for n in ast.walk(ast.parse(LEGACY.read_text()))
                  if isinstance(n, ast.FunctionDef) and n.name == "ingest")
    branch = next(n for n in ast.walk(ingest) if isinstance(n, ast.If)
                  and n.body and isinstance(n.body[0],ast.Assign)
                  and isinstance(n.body[0].targets[0],ast.Name)
                  and n.body[0].targets[0].id=="edited_at")
    # Stop at common metadata UPDATE (before actual SMS body, workspace,
    # attachments and subsequent mutations). All effects are mock receipts.
    end = next(i for i,n in enumerate(branch.body) if isinstance(n,ast.If)
               and isinstance(n.test,ast.Compare) and isinstance(n.test.left,ast.Name)
               and n.test.left.id=="values")
    calls=[]
    def execute(sql,args):
        assert "WHERE user_id=? AND source=? AND message_id=? AND conversation_id=?" in sql
        calls.append(("update",args[:7]))
    message = dict(source="local",reconciliation=False,direction="incoming",received_at=10.0,
                   edited_at=0.0,provider_read=False,sender_is_bot=False,
                   provider_reply_to="incoming-reply",provider_thread_id="incoming-thread")
    message.update(changes)
    ns={"previous":previous,"message":SimpleNamespace(**message),"user_id":"fictional-owner",
        "self":SimpleNamespace(_invalidate_message_summary=lambda *_:calls.append(("summary",)),
                               _connection=SimpleNamespace(execute=execute)),
        "conversation_id":"fictional-chat"}
    ns["message"].message_id="fictional-key"
    exec(compile(ast.Module(body=branch.body[:end+1],type_ignores=[]),str(LEGACY),"exec"),ns)
    return ns["values"],calls


def prior(**changes):
    result=dict(direction="incoming",received_at=10.0,edited_at=12.0,provider_read=1,
                sender_is_bot=0,provider_reply_to="old-reply",provider_thread_id="old-thread")
    result.update(changes)
    return result


def test_sticky_read_and_prior_reply_thread_noop_but_edit_invalidation():
    assert merge_observed(prior())==(("incoming",10.0,1,0,12.0,"old-reply","old-thread"),[("summary",)])
    assert merge_observed(prior(),edited_at=12.0)==(("incoming",10.0,1,0,12.0,"old-reply","old-thread"),[])


def test_incoming_values_and_previous_nullable_provider_fields():
    values,calls=merge_observed(prior(provider_read=None,provider_reply_to="",provider_thread_id=None),
        direction="outgoing",received_at=14.0,provider_read=False,sender_is_bot=True,edited_at=16.0)
    assert values==("outgoing",14.0,False,1,16.0,"incoming-reply","incoming-thread")
    assert calls==[("summary",),("update",values)]
    assert merge_observed(prior(provider_read=0),provider_read=None,edited_at=12.0)[1]==[]


def test_sms_reconciliation_body_comparison_is_separate():
    # A missing body observation is not the same as equality. The old branch
    # really attempts the body comparison when timings are otherwise unchanged.
    with pytest.raises(KeyError,match="body"):
        merge_observed(prior(),source="sms",reconciliation=True,edited_at=12.0)
