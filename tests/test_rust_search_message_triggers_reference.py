from pathlib import Path
import ast
import re
import sqlite3

ROOT = Path(__file__).resolve().parents[1]
NATIVE = ROOT / "rust/userio-read-store/src/search_message_triggers.rs"
BASE = ROOT / "rust/userio-read-store/src/search_document_base_schema.rs"
LEGACY = ROOT / "src/universal_userio/search.py"


def exact_legacy_triggers():
    tree=ast.parse(LEGACY.read_text())
    fn=next(x for x in tree.body if isinstance(x,ast.FunctionDef) and x.name=="_initialize_search")
    loop=next(x for x in fn.body if isinstance(x,ast.For)
              and "search_message_" in ast.unparse(x))
    output=[]
    exec(compile(ast.Module(body=[loop],type_ignores=[]),"<legacy message trigger loop>","exec"),
         {"db":None,"_execute_schema":lambda _,sql:output.append(sql)})
    return output


def native_triggers():
    return re.findall(r'r#"(CREATE TRIGGER search_message_.*? END;)"#',
                      NATIVE.read_text(),re.S)


def canonical(sql):
    # The fixed definitions contain significant single-quoted spaces.
    parts=sql.split("'")
    return "'".join(part if i%2 else "".join(part.split()) for i,part in enumerate(parts))


def test_exact_legacy_three_fixed_triggers():
    assert list(map(canonical,native_triggers())) == list(map(canonical,exact_legacy_triggers()))


def test_disposable_two_owner_message_trigger_lifecycle_matches_legacy():
    source=LEGACY.read_text()
    fn=next(x for x in ast.parse(source).body
            if isinstance(x,ast.FunctionDef) and x.name=="normalize")
    scope={"re":re,"unicodedata":__import__("unicodedata")}
    exec(compile(ast.Module(body=[fn],type_ignores=[]),"<legacy normalize>","exec"),scope)
    base_ddl=re.findall(r'\("[^"]+", "[^"]+", "(CREATE .*?)"\)',BASE.read_text(),re.S)
    assert len(base_ddl)==7
    results=[]
    for triggers in (exact_legacy_triggers(),native_triggers()):
        with sqlite3.connect(":memory:") as db:
            db.create_function("userio_search_text",1,scope["normalize"],deterministic=True)
            db.execute("BEGIN")
            db.execute("""CREATE TABLE messages(user_id TEXT NOT NULL,source TEXT NOT NULL,
                message_id TEXT NOT NULL,conversation_id TEXT NOT NULL,sender TEXT NOT NULL,
                body TEXT NOT NULL,deleted_at REAL,PRIMARY KEY(user_id,source,message_id))""")
            for ddl in base_ddl + triggers:
                db.execute(ddl)
            db.execute("INSERT INTO messages VALUES('toy-a','toy','same','chat-a','ЁЖ','alpha',NULL)")
            db.execute("INSERT INTO messages VALUES('toy-b','toy','same','chat-b','B','beta',NULL)")
            db.execute("INSERT INTO messages VALUES('toy-a','toy','hidden','chat-a','A','hidden',1)")
            db.execute("UPDATE messages SET body='gamma',conversation_id='moved' WHERE user_id='toy-a' AND message_id='same'")
            db.execute("UPDATE messages SET deleted_at=2 WHERE user_id='toy-b'")
            db.execute("UPDATE messages SET deleted_at=NULL WHERE user_id='toy-b'")
            db.execute("DELETE FROM messages WHERE user_id='toy-a'")
            rows=db.execute("SELECT user_id,conversation_id,kind,text FROM search_documents ORDER BY user_id").fetchall()
            hits=db.execute("SELECT text FROM search_fts WHERE search_fts MATCH 'beta'").fetchall()
            misses=db.execute("SELECT text FROM search_fts WHERE search_fts MATCH 'gamma'").fetchall()
            results.append((rows,hits,misses))
            db.rollback()
            assert db.execute("SELECT count(*) FROM sqlite_schema").fetchone()==(0,)
    assert results == [([("toy-b","chat-b","message","beta b")],[("beta b",)],[])]*2



def test_exact_existing_trigger_storage_and_scalar_metadata():
    with sqlite3.connect(":memory:") as db:
        db.execute("CREATE TABLE messages(dummy TEXT)")
        for ddl in native_triggers():
            db.execute(ddl)
            name=ddl.split()[2]
            stored=db.execute("SELECT sql FROM sqlite_schema WHERE name=?",(name,)).fetchone()[0]
            assert stored.strip().rstrip(";") == ddl.strip().rstrip(";")
        db.create_function("userio_search_text",1,lambda value:"",deterministic=True)
        assert db.execute("""SELECT count(*) FROM pragma_function_list
           WHERE name='userio_search_text' AND builtin=0 AND type='s' AND narg=1
           AND enc='utf8' AND (flags & 2048) != 0""").fetchone()==(1,)
