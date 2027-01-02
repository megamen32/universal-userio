"""Exact legacy existing-schema marker branch on fictional catalogue/SQLite."""
import ast
import re
import sqlite3
from pathlib import Path
import pytest

ROOT=Path(__file__).resolve().parents[1]
RUST=ROOT/"rust/userio-read-store/src"
SEARCH=ROOT/"src/universal_userio/search.py"

def legacy():
    tree=ast.parse(SEARCH.read_text())
    objects=next(n for n in tree.body if isinstance(n,ast.Assign) and isinstance(n.targets[0],ast.Name) and n.targets[0].id=="_SEARCH_INIT_OBJECTS")
    func=next(n for n in tree.body if isinstance(n,ast.FunctionDef) and n.name=="_search_schema_ready")
    namespace={"sqlite3":sqlite3}
    exec(compile(ast.Module(body=[objects,func],type_ignores=[]),"<legacy marker fixture>","exec"),namespace)
    return namespace["_SEARCH_INIT_OBJECTS"],namespace["_search_schema_ready"]

def marker_query():
    source=(RUST/"search_existing_init_observation.rs").read_text()
    return re.search(r'const MARKER_QUERY: &str = r#"(.*?)"#;',source,re.S).group(1)

def test_actual_exclusive_custody_same_catalogue_and_no_marker_write():
    source=(RUST/"search_existing_init_observation.rs").read_text()
    assert "mod search_existing_init_observation;" in (RUST/"search_normalization_custody.rs").read_text()
    for fragment in ("impl SearchNormalizationCustody<'_>","self.transaction.as_ref()",
        "observe_search_catalogue(transaction)","recheck_for(transaction)",
        'ValueRef::Text(value) if value == b"0"', 'ValueRef::Text(value) if value == b"1"',
        "LegacyStructureSkip","WriterNeeded","MissingMarker","InvalidMarker",
        "MissingActualCorpusSnapshot","MissingActualStartupCustody"):
        assert fragment in source
    for forbidden in ("INSERT ","UPDATE ","DELETE ","execute(","register_search_text_udf","remove_function","commit()"):
        assert forbidden not in source

@pytest.mark.parametrize("value,expected",[(None,False),("0",True),("1",True),("2",False),(" 1",False),(b"1",False),(0,True)])
def test_exact_marker_type_and_existing_schema_predicate(value,expected):
    objects,legacy_ready=legacy()
    with sqlite3.connect(":memory:") as db:
        db.execute("CREATE TABLE fixture_dummy(x TEXT)")
        for typ,name in sorted(objects):
            if typ=="table":
                fields="key TEXT PRIMARY KEY,value TEXT NOT NULL" if name=="search_index_state" else "x TEXT"
                db.execute(f"CREATE TABLE {name}({fields})")
            elif typ=="index": db.execute(f"CREATE INDEX {name} ON fixture_dummy(x)")
            else: db.execute(f"CREATE TRIGGER {name} AFTER UPDATE ON fixture_dummy BEGIN SELECT 1; END")
        if value is not None:
            db.execute("INSERT INTO search_index_state VALUES('text_backfill_complete',?)",(value,))
        db.execute("PRAGMA query_only=ON")
        before=db.total_changes
        rows=db.execute(marker_query()).fetchall()
        shape_marker_match=len(rows)==1 and type(rows[0][0]) is str and rows[0][0] in {"0","1"}
        assert shape_marker_match is expected
        assert legacy_ready(db) is expected
        assert db.total_changes==before

def test_missing_structure_never_skips_even_valid_marker():
    _,legacy_ready=legacy()
    with sqlite3.connect(":memory:") as db:
        db.execute("CREATE TABLE search_index_state(key TEXT PRIMARY KEY,value TEXT NOT NULL)")
        db.execute("INSERT INTO search_index_state VALUES('text_backfill_complete','1')")
        assert db.execute(marker_query()).fetchone()==("1",)
        assert legacy_ready(db) is False
