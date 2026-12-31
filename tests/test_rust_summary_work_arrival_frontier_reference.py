import ast,sqlite3
from pathlib import Path
from contextlib import nullcontext
LEGACY=Path(__file__).resolve().parents[1]/"src/universal_userio/store.py"

def store(rows,cache=None):
    tree=ast.parse(LEGACY.read_text())
    defs=[next(n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name==name)
          for name in ("_message_anchor","conversation_summary","conversation_summary_work")]
    ns={}
    exec(compile(ast.fix_missing_locations(ast.Module(body=defs,type_ignores=[])),str(LEGACY),"exec"),ns)
    class Store:
        _lock=nullcontext()
        def _user(self,uid):return uid
        def resolve_conversation_id(self,c,**kw):return c
        def context_settings(self,**kw):return {"summary_token_budget":100}
        def _purge_conversation_summaries(self,**kw):return 0
        def account_ai_disabled(self,*a,**kw):return False
        def _summary_cache_enabled_for(self,*a,**kw):return True
        def attachments_for_message(self,**kw):return []
    for name in ("_message_anchor","conversation_summary","conversation_summary_work"):
        setattr(Store,name,ns[name])
    s=Store();db=s._connection=sqlite3.connect(":memory:")
    db.row_factory=sqlite3.Row
    db.executescript("CREATE TABLE conversations(user_id,id,source,conversation_kind,account_ref); INSERT INTO conversations VALUES('fictional-owner','chat','local','direct','account'); CREATE TABLE messages(user_id,conversation_id,message_id,source,sender,body,direction,received_at,deleted_at); CREATE TABLE conversation_summaries(user_id,conversation_id,summary,through_message_rowid,through_message_id,summarized_message_count,updated_at);")
    db.executemany("INSERT INTO messages(rowid,user_id,conversation_id,message_id,source,sender,body,direction,received_at,deleted_at) VALUES(?,'fictional-owner','chat',?,'local','','','incoming',?,?)",[(i,str(i),t,1 if d else None) for i,t,d in rows])
    if cache is not None:db.execute("INSERT INTO conversation_summaries VALUES('fictional-owner','chat','',?,'fixture',?,1)",(cache,cache))
    db.commit()
    return s

def run(s,anchor=None):
    return s.conversation_summary_work("chat",through_message_rowid=anchor,user_id="fictional-owner")

def test_actual_legacy_late_history_block_and_deleted_highwater():
    result=run(store([(1,1,False),(2,2,False),(3,5,False),(4,4,False),(5,6,False),(6,3,False),(7,99,True)]),3)
    assert [r["message_rowid"] for r in result["new_messages"]]==[1,2,4,3]
    assert result["history_highwater"]==7

def test_actual_legacy_cache_conflict_and_unresolved():
    s=store([(1,1,False),(2,2,False),(3,5,False),(4,6,False)],4)
    assert run(s,3) is None
    assert run(s,999) is None

def test_actual_legacy_limit_before_time_sort():
    result=run(store([(i,102-i,False) for i in range(1,102)]))
    assert [r["message_rowid"] for r in result["new_messages"]]==list(range(100,0,-1))
    assert result["history_highwater"]==101
