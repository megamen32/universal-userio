import ast
from pathlib import Path
from types import SimpleNamespace

LEGACY=Path(__file__).resolve().parents[1]/"src/universal_userio/store.py"


def observed_ordinal_sequence(prior, incoming, inserted=False, previous=True):
    fn=next(n for n in ast.walk(ast.parse(LEGACY.read_text()))
            if isinstance(n,ast.FunctionDef) and n.name=="ingest")
    with_node=next(n for n in fn.body if isinstance(n,ast.With))
    start=next(i for i,n in enumerate(with_node.body) if isinstance(n,ast.Assign)
               and isinstance(n.targets[0],ast.Name) and n.targets[0].id=="max_attachment_rows")
    end=next(i for i,n in enumerate(with_node.body[start:],start) if isinstance(n,ast.If)
             and ast.unparse(n.test)=="message.source == 'max' and max_attachment_rows")
    calls=[]
    class MockConnection:
        def execute(self,sql,args):
            if "SELECT idx FROM message_attachments" in sql:
                assert args==("fictional-owner","fictional-key")
                calls.append(("prior",))
                return [{"idx":idx} for idx in prior]
            assert "DELETE FROM message_attachments WHERE user_id=? AND source='max'" in sql
            assert args[:2]==("fictional-owner","fictional-key")
            calls.append(("stale",list(args[2:])))
            return None
    def upsert(*,source,message_id,attachment,user_id,skip_unchanged,_in_transaction):
        assert (source,message_id,user_id,skip_unchanged)==("max","fictional-key","fictional-owner",True)
        calls.append(("upsert",attachment["idx"]))
    ns={"self":SimpleNamespace(_connection=MockConnection(),upsert_attachment=upsert),
        "message":SimpleNamespace(source="max",message_id="fictional-key",reconciliation=False,
                                  attachments=[{"idx":idx} for idx in incoming]),
        "inserted":inserted,"previous":{} if previous else None,"user_id":"fictional-owner",
        "passive":False,"_in_transaction":True}
    exec(compile(ast.Module(body=with_node.body[start:end+1],type_ignores=[]),str(LEGACY),"exec"),ns)
    return calls


def test_ordered_upserts_precede_sorted_stale_set():
    assert observed_ordinal_sequence([9,4,2,1],[4,2,5])==[
        ("prior",),("upsert",4),("upsert",2),("upsert",5),("stale",[1,9])]


def test_empty_prior_and_incoming_are_distinct():
    assert observed_ordinal_sequence([3,1],[])==[("prior",),("stale",[1,3])]
    assert observed_ordinal_sequence([],[],inserted=True,previous=False)==[("prior",)]
    assert observed_ordinal_sequence([3,1],[],inserted=False,previous=False)==[]


def test_legacy_duplicate_ordinals_need_sequential_observations():
    # The historical loop performs both upserts. Native one-snapshot planning
    # cannot infer the second pre-state and therefore refuses this shape.
    assert observed_ordinal_sequence([2,7],[2,2])==[("prior",),("upsert",2),("upsert",2),("stale",[7])]
