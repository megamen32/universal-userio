from pathlib import Path
import ast
import re
import sqlite3

ROOT=Path(__file__).resolve().parents[1]
MODULE=ROOT/"rust/userio-read-store/src/task_immutable_trigger_schema.rs"
STORE=ROOT/"src/universal_userio/store.py"


def legacy_triggers():
    tree=ast.parse(STORE.read_text())
    fn=next(x for x in ast.walk(tree) if isinstance(x,ast.FunctionDef) and x.name=="_data_schema")
    captured=[]
    class FakeConnection:
        def execute(self,sql):
            captured.append(sql.strip())
    class FakeStore:
        _connection=FakeConnection()
    for stmt in fn.body:
        if isinstance(stmt,ast.Expr) and isinstance(stmt.value,ast.Call):
            args=stmt.value.args
            if args and isinstance(args[0],ast.Constant) and isinstance(args[0].value,str) and "CREATE TRIGGER IF NOT EXISTS task_" in args[0].value:
                captured.append(args[0].value.strip())
        elif isinstance(stmt,ast.For) and "CREATE TRIGGER IF NOT EXISTS" in ast.unparse(stmt) and "task_mandate_draft_claims" in ast.unparse(stmt):
            exec(compile(ast.Module(body=[stmt],type_ignores=[]),"<legacy immutable trigger loop>","exec"),{"self":FakeStore()})
    return captured


def native_triggers():
    return re.findall(r'r#"(CREATE TRIGGER IF NOT EXISTS main\..*? END)"#',MODULE.read_text(),re.S)


def test_exact_twelve_legacy_immutable_triggers_and_order():
    assert [s.replace("main.","",1) for s in native_triggers()]==legacy_triggers()
    assert len(native_triggers())==12


def rejects(db,sql,message):
    try:
        db.execute(sql)
    except sqlite3.IntegrityError as exc:
        assert str(exc)==message
    else:
        raise AssertionError("forbidden synthetic mutation was accepted")


def test_synthetic_immutable_predicates_and_legacy_revocation_match():
    source=STORE.read_text()
    for triggers in (legacy_triggers(),native_triggers()):
        with sqlite3.connect(":memory:") as db:
            for name in ("task_mandates","task_mandate_operations"):
                db.execute(re.search(r"CREATE TABLE IF NOT EXISTS "+name+r"\b.*?;",source,re.S).group())
            for name in ("task_contact_identity_bindings","task_contact_qualifications",
                         "task_mandate_qualifications","task_mandate_draft_claims"):
                db.execute("CREATE TABLE "+name+"(v TEXT)")
                db.execute("INSERT INTO "+name+" VALUES('toy')")
            db.execute("""INSERT INTO task_mandates VALUES
                        ('toy-owner','toy-id','toy-issuer','toy-task','toy-actor','toy-account',
                         'toy-channel','[]','toy-purpose',1,1,'toy-hash',1,2,NULL)""")
            db.execute("""INSERT INTO task_mandate_operations VALUES
                        ('toy-owner','toy-id','toy-op',1,'toy-hash','{}','toy-status',1)""")
            for sql in triggers:
                db.execute(sql)
                name=re.search(r"CREATE TRIGGER IF NOT EXISTS (?:main\.)?(\w+)",sql).group(1)
                stored=db.execute("SELECT sql FROM sqlite_schema WHERE name=?",(name,)).fetchone()[0]
                canonical=sql.replace("IF NOT EXISTS main.","",1).replace("IF NOT EXISTS ","",1)
                assert stored.strip().rstrip(";")==canonical.strip().rstrip(";")
            rejects(db,"UPDATE task_mandates SET purpose='changed'","task mandate policy is immutable")
            rejects(db,"UPDATE task_mandates SET user_id='other-toy'","task mandate policy is immutable")
            rejects(db,"UPDATE task_mandates SET version=2","task mandate policy is immutable")
            rejects(db,"DELETE FROM task_mandates","task mandates are durable")
            db.execute("UPDATE task_mandates SET purpose=purpose")
            db.execute("UPDATE task_mandates SET revoked_at=3,version=2")
            rejects(db,"UPDATE task_mandates SET revoked_at=NULL","task mandate policy is immutable")
            assert db.execute("SELECT user_id,purpose,version,revoked_at FROM task_mandates").fetchone()==(
                "toy-owner","toy-purpose",2,3.0)
            rejects(db,"UPDATE task_mandate_operations SET status='changed'","task mandate reservations are immutable")
            rejects(db,"DELETE FROM task_mandate_operations","task mandate reservations are durable")
            assert db.execute("SELECT status FROM task_mandate_operations").fetchone()==("toy-status",)
            for name,label in [
                ("task_contact_identity_bindings","task contact identity bindings"),
                ("task_contact_qualifications","task contact qualifications"),
                ("task_mandate_qualifications","task mandate qualification bindings"),
                ("task_mandate_draft_claims","task mandate draft bindings"),
            ]:
                rejects(db,"UPDATE "+name+" SET v='changed'",label+" are immutable")
                rejects(db,"DELETE FROM "+name,label+" are durable")
                assert db.execute("SELECT v FROM "+name).fetchone()==("toy",)
