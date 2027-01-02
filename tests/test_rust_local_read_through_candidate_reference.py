import ast
import re
from contextlib import nullcontext
from pathlib import Path
from types import SimpleNamespace
import pytest

ROOT=Path(__file__).resolve().parents[1]
LEGACY=ROOT/"src/universal_userio/store.py"
SOURCE=ROOT/"rust/userio-read-store/src/local_read_through_candidate.rs"


def observed_legacy(cursor,second_alias="canonical-chat"):
    fn=next(n for n in ast.walk(ast.parse(LEGACY.read_text()))
            if isinstance(n,ast.FunctionDef) and n.name=="mark_read_through")
    calls=[]
    class MockConnection:
        def __enter__(self):return self
        def __exit__(self,*_):return False
        def execute(self,sql,args):
            calls.append((" ".join(sql.split()),args))
            return SimpleNamespace(rowcount=0)
    def resolve(cid,*,user_id):
        assert user_id=="fictional-owner"
        return {"old-chat":"canonical-chat","canonical-chat":second_alias}.get(cid,cid)
    def read_cursor(cid,mid,*,user_id):
        assert mid=="fictional-key"
        calls.append(("cursor-conversation",resolve(cid,user_id=user_id)))
        return cursor
    ns={"time":SimpleNamespace(time=lambda:30.0)}
    exec(compile(ast.Module(body=[fn],type_ignores=[]),str(LEGACY),"exec"),ns)
    store=SimpleNamespace(resolve_conversation_id=resolve,read_cursor=read_cursor,_user=lambda u:u,
                          _lock=nullcontext(),_connection=MockConnection())
    result=ns[fn.name](store,"old-chat","fictional-key",user_id="fictional-owner")
    return result,calls


def statement():
    text=re.search(r'const MARK_READ_THROUGH:\s*&str\s*=\s*"([^"]*)";',SOURCE.read_text()).group(1)
    return " ".join(text.split())


def test_exact_predicate_boundary_and_outgoing_cursor_legacy_source():
    result,calls=observed_legacy({"rowid":8,"received_at":20.0,"direction":"outgoing"})
    assert result==0
    assert calls==[("cursor-conversation","canonical-chat"),
        (statement(),(30.0,"fictional-owner","canonical-chat",20.0,20.0,8))]
    sql=statement()
    assert "deleted_at IS NULL AND direction!='outgoing'" in sql
    assert "(received_at<? OR (received_at=? AND rowid<=?)) AND seen_at IS NULL" in sql
    assert "source=" not in sql and "provider_read" not in sql


def test_legacy_double_alias_can_observe_different_cursor_chat():
    _,calls=observed_legacy({"rowid":8,"received_at":20.0,"direction":"incoming"},second_alias="second-hop")
    # Old UPDATE still targets the first alias despite cursor lookup second hop.
    # Native proposal refuses this incoherent cross-chat boundary.
    assert calls==[("cursor-conversation","second-hop"),
        (statement(),(30.0,"fictional-owner","canonical-chat",20.0,20.0,8))]


def test_missing_cursor_is_legacy_error():
    with pytest.raises(ValueError,match="message does not belong"):
        observed_legacy(None)
