import ast
import re
from pathlib import Path
from types import SimpleNamespace

ROOT=Path(__file__).resolve().parents[1]
LEGACY=ROOT/"src/universal_userio/store.py"
SOURCE=ROOT/"rust/userio-read-store/src/summary_invalidation_candidates.rs"


def captured_message():
    fn=next(n for n in ast.walk(ast.parse(LEGACY.read_text()))
            if isinstance(n,ast.FunctionDef) and n.name=="_invalidate_message_summary")
    calls=[]
    ns={}
    exec(compile(ast.Module(body=[fn],type_ignores=[]),str(LEGACY),"exec"),ns)
    store=SimpleNamespace(_connection=SimpleNamespace(execute=lambda sql,args:calls.append((" ".join(sql.split()),args))))
    ns[fn.name](store,"fictional-owner","local","fictional-key")
    return calls[0]


def captured_late(inserted):
    fn=next(n for n in ast.walk(ast.parse(LEGACY.read_text()))
            if isinstance(n,ast.FunctionDef) and n.name=="ingest")
    branch=next(n for n in ast.walk(fn) if isinstance(n,ast.If)
                and isinstance(n.test,ast.Name) and n.test.id=="inserted"
                and "DELETE FROM conversation_summaries" in ast.unparse(n))
    calls=[]
    ns={"inserted":inserted,"user_id":"fictional-owner","conversation_id":"fictional-chat",
        "message":SimpleNamespace(received_at=12.0),
        "self":SimpleNamespace(_connection=SimpleNamespace(execute=lambda sql,args:calls.append((" ".join(sql.split()),args))))}
    exec(compile(ast.Module(body=[branch],type_ignores=[]),str(LEGACY),"exec"),ns)
    return calls


def source_statement(name):
    value=re.search(r'const '+name+r':\s*&str\s*=\s*"([^"]*)";',SOURCE.read_text()).group(1)
    return " ".join(value.split())


def test_exact_message_invalidation_predicate_and_args():
    sql,args=captured_message()
    assert sql==source_statement("INVALIDATE_MESSAGE_SUMMARY")
    assert args==("fictional-owner","fictional-owner","local","fictional-key")
    assert "m.conversation_id=conversation_summaries.conversation_id" in sql


def test_exact_late_insert_branch_predicate_no_source_or_deleted_filter():
    assert captured_late(False)==[]
    [(sql,args)]=captured_late(True)
    assert sql==source_statement("INVALIDATE_LATE_INSERT")
    assert args==("fictional-owner","fictional-chat","fictional-owner","fictional-chat",12.0)
    assert "m.rowid<=conversation_summaries.through_message_rowid AND m.received_at>=?" in sql
    assert "m.source" not in sql and "deleted_at" not in sql
