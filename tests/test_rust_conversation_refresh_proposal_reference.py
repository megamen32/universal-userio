import ast
import re
from pathlib import Path
from types import SimpleNamespace

ROOT=Path(__file__).resolve().parents[1]
LEGACY=ROOT/"src/universal_userio/store.py"
SOURCE=ROOT/"rust/userio-read-store/src/conversation_refresh_proposal.rs"


def observed_refresh(inserted,sender_equal,body_changed=False):
    fn=next(n for n in ast.walk(ast.parse(LEGACY.read_text()))
            if isinstance(n,ast.FunctionDef) and n.name=="ingest")
    with_node=next(n for n in fn.body if isinstance(n,ast.With))
    start=next(i for i,n in enumerate(with_node.body) if isinstance(n,ast.Assign)
               and isinstance(n.targets[0],ast.Name) and n.targets[0].id=="conversation_sender")
    statements=with_node.body[start:start+3]
    assert isinstance(statements[-1],ast.If) and ast.unparse(statements[-1].test)=="inserted"
    calls=[]
    class Cursor:
        def __init__(self,value):self.value=value
        def fetchone(self):return self.value
    class MockConnection:
        def execute(self,sql,args):
            if sql.startswith("SELECT sender"):
                return Cursor({"sender":"fictional-label" if sender_equal else "old-fictional-label"})
            if sql.startswith("SELECT body"):
                # Only fictional equality markers; no actual message content.
                return Cursor({"body":"old-fictional-marker","edited_at":None})
            if sql.startswith("UPDATE conversations SET sender"):
                calls.append(("sender",sql,args[1:]))
            elif sql.startswith("UPDATE conversations SET updated_at"):
                calls.append(("time",sql,args))
            elif sql.startswith("UPDATE messages SET body"):
                calls.append(("body-change",))
            else:
                raise AssertionError("unexpected legacy branch")
    ns={"self":SimpleNamespace(_connection=MockConnection(),_invalidate_message_summary=lambda *_:calls.append(("summary",))),
        "user_id":"fictional-owner","conversation_id":"fictional-chat","inserted":inserted,"now":17.5,
        "message":SimpleNamespace(sender="fictional-label",body="new-fictional-marker" if body_changed else "old-fictional-marker",
                                  source="local",reconciliation=False,message_id="fictional-key",edited_at=0.0)}
    exec(compile(ast.Module(body=statements,type_ignores=[]),str(LEGACY),"exec"),ns)
    return calls


def test_exact_sender_time_fixed_sources_and_insert_branch():
    native=SOURCE.read_text()
    sender_sql=re.search(r'const REFRESH_SENDER:\s*&str\s*=\s*"([^"]*)";',native).group(1)
    time_sql=re.search(r'const REFRESH_TIME:\s*&str\s*=\s*"([^"]*)";',native).group(1)
    assert observed_refresh(True,False)==[("sender",sender_sql,("fictional-owner","fictional-chat")),
        ("time",time_sql,(17.5,"fictional-owner","fictional-chat"))]
    assert observed_refresh(True,True)==[("time",time_sql,(17.5,"fictional-owner","fictional-chat"))]


def test_replay_attachment_only_or_no_body_change_has_no_time_update():
    native=SOURCE.read_text()
    sender_sql=re.search(r'const REFRESH_SENDER:\s*&str\s*=\s*"([^"]*)";',native).group(1)
    assert observed_refresh(False,False,False)==[("sender",sender_sql,("fictional-owner","fictional-chat"))]
    assert observed_refresh(False,True,False)==[]


def test_confirmed_ordinary_body_change_precedes_time_refresh():
    time_sql=re.search(r'const REFRESH_TIME:\s*&str\s*=\s*"([^"]*)";',SOURCE.read_text()).group(1)
    assert observed_refresh(False,True,True)==[("summary",),("body-change",),("time",time_sql,(17.5,"fictional-owner","fictional-chat"))]
