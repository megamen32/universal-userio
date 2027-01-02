"""Actual fixed SQLite candidate/final readers and legacy rank/mode on toy rows."""
import ast
import json
import pathlib
import re
import sqlite3

ROOT = pathlib.Path(__file__).resolve().parents[1]
CRATE = ROOT / "rust/userio-read-store"

def fixture():
    db = sqlite3.connect(":memory:")
    db.executescript((CRATE / "tests/fixtures/search_exact_composition.sql").read_text())
    return db

def selected_candidates(db, owner="fixture-owner", limit=2):
    source = (CRATE / "src/search_exact_page.rs").read_text()
    head = re.search(r'let mut sql = String::from\(\s*"(.*?)"\s*\);', source, re.S).group(1)
    fixed = re.search(r'sql.push_str\(\s*"(\) AND \+d.user_id=.*?)"\s*,\s*\);', source, re.S).group(1)
    order = re.search(r'sql.push_str\("( ORDER BY m.received_at.*?)"\);', source).group(1)
    sql = head + " AND instr(t.text,?)>0" * 2 + fixed + " AND c.source=?" + order
    rows = db.execute(sql, ('"alpha" AND "beta"',owner,"alpha","beta",owner,owner,"telegram",limit,0)).fetchall()
    return [[row[0], row[2], row[5], row[6], row[1], row[3]] for row in rows]

def final_rows(db, selected, owner="fixture-owner"):
    source = (CRATE / "src/search_final_rows.rs").read_text()
    sql = re.search(r'const QUERY: &str = "(.*?)";', source, re.S).group(1)
    return db.execute(sql, (owner,json.dumps(selected),"telegram",None,None)).fetchall()

def test_original_exact_locs_only_and_no_new_candidate_refill():
    db = fixture()
    selected = selected_candidates(db)
    assert [row[1] for row in selected] == [13,10]
    # Current fictional edit and new index candidate, both after selection.
    db.execute("UPDATE messages SET body='changed unrelated' WHERE rowid=13")
    db.execute("INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,body,sender,received_at,direction,provider_thread_id,provider_reply_to) VALUES(20,'fixture-owner','telegram','telegram:a|42:20','chat','alpha beta','Fictional new',200,'incoming','','')")
    db.execute("INSERT INTO search_documents VALUES(120,'fixture-owner','chat','message',20,'alpha beta fictional new')")
    db.execute("INSERT INTO search_fts(rowid,text) VALUES(120,'alpha beta fictional new')")
    assert [row[1] for row in selected_candidates(db)] == [20,13]
    rows = final_rows(db, selected)
    assert [row[2] for row in rows] == [13,10]
    # Native exact revalidation checks actual body/sender, not old indexed text.
    assert "alpha" not in rows[0][4].lower() and "beta" not in rows[0][4].lower()
    assert "alpha beta" in rows[1][4].lower()
    assert final_rows(db, selected, "other-owner") == []
    db.execute("UPDATE messages SET deleted_at=201 WHERE rowid=13")
    assert [row[2] for row in final_rows(db, selected)] == [10]
    db.close()

def test_exact_semantic_order_and_mode_of_untruncated_selection():
    source = ast.parse((ROOT / "src/universal_userio/search.py").read_text())
    search = next(n for n in source.body if isinstance(n,ast.FunctionDef) and n.name=="search_messages")
    mode = next(n for n in source.body if isinstance(n,ast.FunctionDef) and n.name=="_mode_used")
    order = next(n for n in ast.walk(search) if isinstance(n,ast.Assign) and any(isinstance(i,ast.Name) and i.id=="order" for i in n.targets))
    sorter = next(n for n in ast.walk(search) if isinstance(n,ast.Call) and isinstance(n.func,ast.Attribute) and n.func.attr=="sort" and isinstance(n.func.value,ast.Name) and n.func.value.id=="selected")
    env={"Mapping":dict,"Sequence":list,"Any":object}
    exec(compile(ast.Module(body=[mode,order],type_ignores=[]),"legacy","exec"),env)
    rows=[(10,"exact",1.0),(20,"semantic",0.9),(21,"semantic",0.9),(22,"semantic",0.1)]
    env["selected"]=rows
    eval(compile(ast.Expression(sorter),"legacy","eval"),env)
    assert [r[0] for r in rows[:1]]==[10]
    assert [r[0] for r in rows[:3]]==[10,20,21]
    assert env["_mode_used"]({"available":True},"hybrid",rows)=="hybrid"
    assert env["_mode_used"]({"available":True},"hybrid",rows[1:])=="semantic"
